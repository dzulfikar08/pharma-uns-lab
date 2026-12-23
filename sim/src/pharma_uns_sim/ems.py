"""Energy meters for the ADC suite, served over Modbus TCP.

One meter per unit (device id = unit number), holding registers from 0:
  0-1  active power, kW     (float32, big-endian word order)
  2-3  energy, kWh          (float32)
  4-5  voltage L-L, V       (float32)
Not a real meter's register map; it is the common shape of one.
"""

from __future__ import annotations

import argparse
import asyncio
import logging
import os
import random
import struct

from pymodbus.simulator import DataType, SimData, SimDevice
from pymodbus.server import StartAsyncTcpServer

log = logging.getLogger("ems-sim")


def regs(*floats: float) -> list[int]:
    out: list[int] = []
    for f in floats:
        hi, lo = struct.unpack(">HH", struct.pack(">f", f))
        out += [hi, lo]
    return out


class Meters:
    """Meter state, advanced once a second; registers are filled in when a client reads them."""

    def __init__(self, units: int, seed: int):
        self.rng = random.Random(seed)
        self.energy = [self.rng.uniform(1000, 5000) for _ in range(units)]
        self.values = [regs(0.0, e, 400.0) for e in self.energy]

    async def tick(self) -> None:
        while True:
            for n in range(len(self.energy)):
                kw = 42.0 + 6 * self.rng.random()
                self.energy[n] += kw / 3600
                self.values[n] = regs(kw, self.energy[n], 400 + self.rng.gauss(0, 1.5))
            await asyncio.sleep(1)

    def action(self, n: int):
        async def fill(function_code, start_address, address, count, current_registers, set_values):
            vals = self.values[n]
            for i in range(len(current_registers)):
                reg = start_address + i
                if 0 <= reg < len(vals):
                    current_registers[i] = vals[reg]
            return None

        return fill


async def run(args: argparse.Namespace) -> None:
    meters = Meters(args.units, args.seed)
    devices = [
        SimDevice(id=n + 1, simdata=[SimData(0, count=16, datatype=DataType.REGISTERS)], action=meters.action(n))
        for n in range(args.units)
    ]
    asyncio.create_task(meters.tick())
    log.info("serving %d meters on :%d", args.units, args.port)
    await StartAsyncTcpServer(context=devices, address=("0.0.0.0", args.port))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--units", type=int, default=min(int(os.environ.get("UNITS", "1")), int(os.environ.get("METERS_MAX", "50"))),
                    help="meters; one per unit for the first 50 units (Modbus ids stop at 247)")
    ap.add_argument("--port", type=int, default=5020)
    ap.add_argument("--seed", type=int, default=11)
    args = ap.parse_args()
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(name)s %(message)s")
    asyncio.run(run(args))


if __name__ == "__main__":
    main()
