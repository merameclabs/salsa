#!/usr/bin/env python3
"""A link that takes its time: slow-link.py PORT MS relays TCP connections to 127.0.0.1:PORT, each
byte MS milliseconds later than it came, either way, in order. It prints the port it listens on (of
127.0.0.1) and runs until it is killed. (`salsa-dev testenv delay` holds a connection's start only.)
"""

import asyncio
import sys


async def carry(reader, writer, delay):
    now = asyncio.get_running_loop().time
    queue = asyncio.Queue()

    async def deliver():
        while True:
            due, data = await queue.get()
            await asyncio.sleep(max(0.0, due - now()))
            if not data:
                writer.close()
                return
            writer.write(data)
            await writer.drain()

    out = asyncio.create_task(deliver())
    data = b"-"
    while data:
        try:
            data = await reader.read(1 << 16)
        except ConnectionError:
            data = b""
        queue.put_nowait((now() + delay, data))
    await out


async def main():
    to, delay = int(sys.argv[1]), float(sys.argv[2]) / 1000

    async def accepted(reader, writer):
        far_reader, far_writer = await asyncio.open_connection("127.0.0.1", to)
        await asyncio.gather(carry(reader, far_writer, delay), carry(far_reader, writer, delay),
                             return_exceptions=True)

    server = await asyncio.start_server(accepted, "127.0.0.1", 0)
    print(server.sockets[0].getsockname()[1], flush=True)
    async with server:
        await server.serve_forever()


asyncio.run(main())
