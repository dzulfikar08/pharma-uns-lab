//! Store-and-forward journal (SQLite, WAL).
//!
//! Every sample is appended here before it is published, and marked delivered when the broker
//! acknowledges the message that carried it (PUBACK). Whatever is not marked after an outage, a
//! broker restart or an edge restart is sent again. Delivered rows are kept for RETAIN_S so a test
//! can reconcile the journal against the historian, then pruned.
//!
//! SQLite runs on its own thread; the async side talks to it over a channel.

use std::time::Duration;

use anyhow::Context;
use rusqlite::{Connection, params, types::Value as Sql};
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};
use uns::{Quality, Sample, Value};

pub struct Stored {
    pub id: i64,
    pub sample: Sample,
}

enum Cmd {
    Append(Vec<Sample>, oneshot::Sender<Vec<i64>>),
    Ack(Vec<i64>),
    /// Undelivered rows with after < id < before, oldest first.
    Fetch {
        after: i64,
        before: i64,
        limit: usize,
        reply: oneshot::Sender<Vec<Stored>>,
    },
    /// (next id, undelivered rows)
    Status(oneshot::Sender<(i64, i64)>),
}

#[derive(Clone)]
pub struct Store {
    tx: mpsc::UnboundedSender<Cmd>,
}

impl Store {
    pub fn open(
        path: &str,
        sync: &str,
        retain: Duration,
        tags: &[String],
    ) -> anyhow::Result<Store> {
        if let Some(dir) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(dir).ok();
        }
        let db = Connection::open(path).with_context(|| format!("open {path}"))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", sync)?;
        db.execute_batch(
            "create table if not exists journal (
                 id        integer primary key autoincrement,
                 tag       integer not null,
                 kind      integer not null,   -- 0 double, 1 int, 2 bool, 3 string, 4 null (Bad, no value)
                 v         any,
                 quality   integer not null,
                 source_ms integer not null,
                 acked     integer not null default 0
             );
             create index if not exists journal_undelivered on journal (id) where acked = 0;
             create table if not exists tags (id integer primary key, path text not null);",
        )?;
        {
            let tx = db.unchecked_transaction()?;
            tx.execute("delete from tags", [])?;
            let mut ins = tx.prepare("insert into tags (id, path) values (?1, ?2)")?;
            for (i, p) in tags.iter().enumerate() {
                ins.execute(params![i as i64, p])?;
            }
            drop(ins);
            tx.commit()?;
        }
        let (next, undelivered) = status(&db)?;
        info!(path, sync, next_id = next, undelivered, "journal open");

        let (tx, mut rx) = mpsc::unbounded_channel::<Cmd>();
        std::thread::Builder::new()
            .name("journal".into())
            .spawn(move || {
                let mut last_prune = std::time::Instant::now();
                while let Some(cmd) = rx.blocking_recv() {
                    if let Err(e) = run(&db, cmd) {
                        warn!("journal: {e:#}");
                    }
                    if last_prune.elapsed() > Duration::from_secs(60) {
                        last_prune = std::time::Instant::now();
                        let cutoff = uns::now_ms() - retain.as_millis() as i64;
                        match db.execute(
                            "delete from journal where acked = 1 and source_ms < ?1",
                            [cutoff],
                        ) {
                            Ok(n) if n > 0 => info!(rows = n, "journal pruned"),
                            Ok(_) => {}
                            Err(e) => warn!("journal prune: {e}"),
                        }
                    }
                }
            })?;
        Ok(Store { tx })
    }

    pub async fn append(&self, s: Vec<Sample>) -> anyhow::Result<Vec<i64>> {
        let (r, rx) = oneshot::channel();
        self.tx
            .send(Cmd::Append(s, r))
            .ok()
            .context("journal gone")?;
        rx.await.context("journal append failed")
    }

    pub fn ack(&self, ids: Vec<i64>) {
        if !ids.is_empty() {
            let _ = self.tx.send(Cmd::Ack(ids));
        }
    }

    pub async fn fetch(
        &self,
        after: i64,
        before: i64,
        limit: usize,
    ) -> anyhow::Result<Vec<Stored>> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(Cmd::Fetch {
                after,
                before,
                limit,
                reply,
            })
            .ok()
            .context("journal gone")?;
        rx.await.context("journal fetch failed")
    }

    pub async fn status(&self) -> anyhow::Result<(i64, i64)> {
        let (r, rx) = oneshot::channel();
        self.tx.send(Cmd::Status(r)).ok().context("journal gone")?;
        rx.await.context("journal status failed")
    }
}

fn status(db: &Connection) -> rusqlite::Result<(i64, i64)> {
    let next: i64 = db.query_row(
        "select coalesce((select seq from sqlite_sequence where name = 'journal'), 0) + 1",
        [],
        |r| r.get(0),
    )?;
    let undelivered: i64 =
        db.query_row("select count(*) from journal where acked = 0", [], |r| {
            r.get(0)
        })?;
    Ok((next, undelivered))
}

fn run(db: &Connection, cmd: Cmd) -> anyhow::Result<()> {
    match cmd {
        Cmd::Append(samples, reply) => {
            let tx = db.unchecked_transaction()?;
            let mut ids = Vec::with_capacity(samples.len());
            {
                let mut ins = tx.prepare_cached(
                    "insert into journal (tag, kind, v, quality, source_ms) values (?1, ?2, ?3, ?4, ?5)",
                )?;
                for s in &samples {
                    let (kind, v) = match &s.value {
                        Value::F64(f) => (0, Sql::Real(*f)),
                        Value::Int(i) => (1, Sql::Integer(*i)),
                        Value::Bool(b) => (2, Sql::Integer(*b as i64)),
                        Value::Str(t) => (3, Sql::Text(t.clone())),
                        Value::Null => (4, Sql::Null),
                    };
                    ins.execute(params![s.tag, kind, v, s.quality.code(), s.source_ms])?;
                    ids.push(tx.last_insert_rowid());
                }
            }
            tx.commit()?;
            let _ = reply.send(ids);
        }
        Cmd::Ack(ids) => {
            let tx = db.unchecked_transaction()?;
            {
                let mut up = tx.prepare_cached("update journal set acked = 1 where id = ?1")?;
                for id in ids {
                    up.execute([id])?;
                }
            }
            tx.commit()?;
        }
        Cmd::Fetch {
            after,
            before,
            limit,
            reply,
        } => {
            let mut q = db.prepare_cached(
                "select id, tag, kind, v, quality, source_ms from journal
                 where acked = 0 and id > ?1 and id < ?2 order by id limit ?3",
            )?;
            let rows = q
                .query_map(params![after, before, limit as i64], |r| {
                    let kind: i64 = r.get(2)?;
                    let v: Sql = r.get(3)?;
                    let value = match (kind, v) {
                        (0, Sql::Real(f)) => Value::F64(f),
                        (0, Sql::Integer(i)) => Value::F64(i as f64),
                        (1, Sql::Integer(i)) => Value::Int(i),
                        (2, Sql::Integer(i)) => Value::Bool(i != 0),
                        (_, Sql::Text(t)) => Value::Str(t),
                        (4, _) => Value::Null,
                        _ => Value::F64(f64::NAN),
                    };
                    Ok(Stored {
                        id: r.get(0)?,
                        sample: Sample {
                            tag: r.get(1)?,
                            value,
                            quality: Quality::from_code(r.get(4)?),
                            source_ms: r.get(5)?,
                        },
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let _ = reply.send(rows);
        }
        Cmd::Status(reply) => {
            let _ = reply.send(status(db)?);
        }
    }
    Ok(())
}
