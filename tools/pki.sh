#!/usr/bin/env bash
# Generates the lab's certificates, keys, passwords and broker credentials into pki/ and secrets/
# (both gitignored). Runs openssl, keytool and the RBAC extension's password hasher inside the broker
# image, so the host needs only Docker. Existing files are kept; `tools/pki.sh --force` starts over.
#
#   pki/ca.crt                      lab CA (pki/private/ca.key signs everything below)
#   pki/{site,dmz}-broker.p12       broker TLS keystores; pki/truststore.p12 holds the CA for client certificates
#   pki/{edge,bridge,historian,probe}.{crt,key}   MQTT client certificates (TLS client auth)
#   pki/rogue.{crt,key}             a client certificate from another CA (negative tests)
#   pki/{site,dmz}-credentials.xml  broker logins (salted PBKDF2 hashes) and topic permissions
#   pki/opcua/dcs-sim/              DCS server certificate, key, and the client certificates it trusts
#   pki/opcua/edge/                 edge OPC UA PKI: own/, private/, trusted/ (the DCS certificate, pinned)
#   pki/opcua/impostor.{der,pem}    same CA and application URI as the edge, not pinned (negative tests)
#   secrets/*.pw                    random passwords, one per identity
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH=$HOME/.kiri/bin:$PATH
[ -S "$HOME/.kiri/run/docker.sock" ] && export DOCKER_HOST=${DOCKER_HOST:-unix://$HOME/.kiri/run/docker.sock}

if [ "${1:-}" = "--force" ]; then rm -rf pki secrets; fi
if [ -f pki/.done ]; then echo "pki/ exists (tools/pki.sh --force to regenerate)"; exit 0; fi
mkdir -p pki secrets
chmod 700 pki secrets

docker build -q -t pharma-uns-lab-broker broker >/dev/null
docker run --rm -i --user "$(id -u):$(id -g)" -v "$PWD:/w" -w /w --entrypoint bash \
  -e GROUP="${SPARKPLUG_GROUP:-labpharma-sg01}" -e NODE="${EDGE_NODE:-edge-adc1}" -e HOST_ID="${PRIMARY_HOST:-historian}" \
  pharma-uns-lab-broker -s <<'EOF'
set -euo pipefail
umask 022
mkdir -p pki/private pki/opcua/dcs-sim/trusted-clients pki/opcua/edge/{own,private,trusted,rejected}
pw() { [ -s "secrets/$1.pw" ] || openssl rand -base64 24 | tr -d '/+=\n' > "secrets/$1.pw"; }
for p in keystore mqtt-edge mqtt-bridge-site mqtt-bridge-dmz mqtt-historian opcua-edge pg-postgres pg-historian; do pw "$p"; done
KS=$(cat secrets/keystore.pw)

ca() { # name subject
  openssl genpkey -quiet -algorithm RSA -pkeyopt rsa_keygen_bits:3072 -out "pki/private/$1.key"
  openssl req -x509 -new -key "pki/private/$1.key" -sha256 -days 825 -subj "$2" \
    -addext "basicConstraints=critical,CA:TRUE,pathlen:0" -addext "keyUsage=critical,keyCertSign,cRLSign" -out "pki/$1.crt"
}
leaf() { # ca out-base cn san eku [extra keyUsage]
  local ku=${6:-digitalSignature,keyEncipherment}
  openssl genpkey -quiet -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$2.key"
  openssl req -new -key "$2.key" -subj "/O=pharma-uns-lab/CN=$3" -out "$2.csr"
  printf 'basicConstraints=critical,CA:FALSE\nkeyUsage=critical,%s\nextendedKeyUsage=%s\nsubjectAltName=%s\n' "$ku" "$5" "$4" > "$2.ext"
  openssl x509 -req -in "$2.csr" -CA "pki/$1.crt" -CAkey "pki/private/$1.key" -CAcreateserial -sha256 -days 825 \
    -extfile "$2.ext" -out "$2.crt" 2>/dev/null
  rm -f "$2.csr" "$2.ext"
}

ca ca "/O=pharma-uns-lab/CN=pharma-uns-lab CA"
ca rogue-ca "/O=somewhere else/CN=rogue CA"

# Brokers: server certificate in a PKCS#12 keystore; the truststore holds the CA that signs client certificates.
for b in site-broker dmz-broker; do
  leaf ca "pki/private/$b" "$b" "DNS:$b" serverAuth
  openssl pkcs12 -export -name "$b" -inkey "pki/private/$b.key" -in "pki/private/$b.crt" -certfile pki/ca.crt \
    -passout "pass:$KS" -out "pki/$b.p12"
done
rm -f pki/truststore.p12
keytool -importcert -noprompt -alias lab-ca -file pki/ca.crt -keystore pki/truststore.p12 -storetype PKCS12 -storepass "$KS" >/dev/null

# MQTT clients.
for c in edge bridge historian probe; do leaf ca "pki/$c" "$c" "DNS:$c" clientAuth; done
leaf rogue-ca pki/rogue probe "DNS:probe" clientAuth

# OPC UA application instance certificates: the SAN URI is the application URI; Basic256Sha256 wants RSA 2048+.
OU=digitalSignature,nonRepudiation,keyEncipherment,dataEncipherment
leaf ca pki/opcua/dcs-sim/server dcs-sim "URI:urn:pharma-uns-lab:dcs-sim,DNS:dcs-sim" serverAuth,clientAuth "$OU"
leaf ca pki/opcua/edge/client edge "URI:urn:pharma-uns-lab:edge,DNS:edge" serverAuth,clientAuth "$OU"
openssl x509 -in pki/opcua/dcs-sim/server.crt -outform DER -out pki/opcua/dcs-sim/server.der
openssl x509 -in pki/opcua/edge/client.crt -outform DER -out pki/opcua/edge/own/cert.der
mv pki/opcua/edge/client.key pki/opcua/edge/private/private.pem
mv pki/opcua/dcs-sim/server.key pki/opcua/dcs-sim/server.pem  # asyncua reads .key as DER
cp pki/opcua/edge/own/cert.der pki/opcua/dcs-sim/trusted-clients/edge.der
# async-opcua trusts a server certificate it finds in trusted/ under "<CN> [<sha1 thumbprint>].der",
# where <CN> is its rendering of the common name ("CN=dcs-sim" with non-alphanumerics as "_").
tp=$(openssl x509 -in pki/opcua/dcs-sim/server.crt -noout -fingerprint -sha1 | cut -d= -f2 | tr -d : | tr 'A-F' 'a-f')
cp pki/opcua/dcs-sim/server.der "pki/opcua/edge/trusted/CN_dcs-sim [$tp].der"
rm -f pki/opcua/edge/client.crt
# A certificate from the same CA with the edge's application URI, but not the pinned one (negative tests).
leaf ca pki/opcua/impostor edge "URI:urn:pharma-uns-lab:edge,DNS:edge" serverAuth,clientAuth "$OU"
openssl x509 -in pki/opcua/impostor.crt -outform DER -out pki/opcua/impostor.der && rm pki/opcua/impostor.crt
mv pki/opcua/impostor.key pki/opcua/impostor.pem
printf 'edge:%s\n' "$(cat secrets/opcua-edge.pw)" > pki/opcua/dcs-sim/users

# Broker logins: salted PBKDF2 hashes (210,000 iterations) and topic permissions per identity.
hash() { java -jar /opt/hivemq/extensions/hivemq-file-rbac-extension/rbac.jar -i 210000 -p "$(cat "secrets/$1.pw")" | tail -1; }
G="spBv1.0/$GROUP"
perm() { printf '        <permission><topic>%s</topic><activity>%s</activity>%s</permission>\n' "$1" "$2" "${3:-}"; }
data_topics() { for t in NBIRTH NDEATH NDATA; do echo "$G/$t/$1"; done; for t in DBIRTH DDEATH DDATA; do echo "$G/$t/$1/+"; done; }
user() { printf '    <user><name>%s</name><password>%s</password><roles><id>%s</id></roles></user>\n' "$1" "$2" "$1"; }
role() { printf '  <role><id>%s</id><permissions>\n' "$1"; cat; printf '  </permissions></role>\n'; }

{
  echo '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
  echo "<!-- Site broker (zone: site operations). Generated by tools/pki.sh. -->"
  echo '<file-rbac><users>'
  user edge "$(hash mqtt-edge)"
  user bridge "$(hash mqtt-bridge-site)"
  echo '</users><roles>'
  { # The edge publishes its own node's Sparkplug messages and reads its commands and the host's STATE.
    for t in $(data_topics "$NODE"); do perm "$t" PUBLISH "<retain>NOT_RETAINED</retain>"; done
    perm "$G/NCMD/$NODE" SUBSCRIBE
    perm "spBv1.0/STATE/$HOST_ID" SUBSCRIBE
  } | role edge
  { # The bridge reads every node's data and writes the host's STATE (retained) and rebirth commands.
    for t in $(data_topics +); do perm "$t" SUBSCRIBE; done
    perm "spBv1.0/STATE/$HOST_ID" PUBLISH "<retain>RETAINED</retain>"
    perm "$G/NCMD/+" PUBLISH "<retain>NOT_RETAINED</retain>"
  } | role bridge
  echo '</roles></file-rbac>'
} > pki/site-credentials.xml

{
  echo '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
  echo "<!-- DMZ broker. Generated by tools/pki.sh. -->"
  echo '<file-rbac><users>'
  user bridge "$(hash mqtt-bridge-dmz)"
  user historian "$(hash mqtt-historian)"
  echo '</users><roles>'
  { # The bridge writes the site's data and reads commands and the host's STATE.
    for t in $(data_topics +); do perm "$t" PUBLISH "<retain>NOT_RETAINED</retain>"; done
    perm "$G/NCMD/+" SUBSCRIBE
    perm "spBv1.0/STATE/$HOST_ID" SUBSCRIBE
  } | role bridge
  { # The historian reads the group's messages and writes its own STATE and rebirth commands.
    perm "$G/#" SUBSCRIBE
    perm "spBv1.0/STATE/$HOST_ID" PUBLISH "<retain>RETAINED</retain>"
    perm "$G/NCMD/+" PUBLISH "<retain>NOT_RETAINED</retain>"
  } | role historian
  echo '</roles></file-rbac>'
} > pki/dmz-credentials.xml

rm -f pki/*.srl
chmod 600 pki/private/*.key
touch pki/.done
EOF
echo "pki/ and secrets/ ready"
