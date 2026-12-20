#!/usr/bin/env python3
"""Minimal protocol-47 server used to validate the Rust client.

It speaks just enough of the 1.8 handshake to log a client in, then serves a
flat world so chunk decoding, collision and movement can be checked without a
real server. No encryption and no compression, which is what a server with
`online-mode=false` and `network-compression-threshold=-1` would do.

Usage: python tools/mock_server.py [--flat-chunks 9] [--port 25599]
"""

import argparse
import socket
import struct
import threading
import time


def write_varint(value: int) -> bytes:
    out = bytearray()
    value &= 0xFFFFFFFF
    while True:
        if value & ~0x7F == 0:
            out.append(value)
            return bytes(out)
        out.append((value & 0x7F) | 0x80)
        value >>= 7


def pack_string(text: str) -> bytes:
    data = text.encode("utf-8")
    return write_varint(len(data)) + data


def pack_position(x: int, y: int, z: int) -> bytes:
    value = ((x & 0x3FFFFFF) << 38) | ((y & 0xFFF) << 26) | (z & 0x3FFFFFF)
    return struct.pack(">q", value)


def frame(payload: bytes) -> bytes:
    return write_varint(len(payload)) + payload


def read_varint(sock) -> int:
    value = 0
    shift = 0
    while True:
        byte = sock.recv(1)
        if not byte:
            raise ConnectionError("eof")
        b = byte[0]
        value |= (b & 0x7F) << shift
        if not b & 0x80:
            return value
        shift += 7


def read_exact(sock, n: int) -> bytes:
    buf = b""
    while len(buf) < n:
        chunk = sock.recv(n - len(buf))
        if not chunk:
            raise ConnectionError("eof")
        buf += chunk
    return buf


def read_frame(sock) -> bytes:
    length = read_varint(sock)
    return read_exact(sock, length)


def build_flat_chunk(cx: int, cz: int, ground_y: int = 16) -> bytes:
    """Two sections: solid stone below `ground_y` (grass on top), air above."""
    sections = 2
    mask = (1 << sections) - 1

    body = bytearray()
    for s in range(sections):
        states = bytearray(4096 * 2)
        for y in range(16):
            world_y = s * 16 + y
            if world_y < ground_y - 1:
                block_id = 1  # stone
            elif world_y == ground_y - 1:
                block_id = 2  # grass
            else:
                block_id = 0
            if block_id:
                state = block_id << 4
                for i in range(256):
                    idx = (y * 256 + i) * 2
                    states[idx] = state & 0xFF
                    states[idx + 1] = state >> 8
        body += states
    for _ in range(sections):
        body += bytes(2048)  # block light
    for _ in range(sections):
        body += b"\xff" * 2048  # sky light
    body += bytes([1] * 256)  # biome = plains

    payload = bytearray()
    payload += write_varint(0x21)
    payload += struct.pack(">ii", cx, cz)
    payload += b"\x01"  # ground-up
    payload += struct.pack(">H", mask)
    payload += struct.pack(">h", len(body))
    payload += write_varint(len(body))
    payload += body
    return frame(bytes(payload))


def build_join(entity_id: int, gamemode: int) -> bytes:
    payload = bytearray()
    payload += write_varint(0x01)
    payload += struct.pack(">i", entity_id)
    payload += bytes([gamemode])
    payload += struct.pack(">b", 0)  # overworld
    payload += bytes([1])  # difficulty
    payload += bytes([20])  # max players
    payload += pack_string("default")
    payload += b"\x00"
    return frame(bytes(payload))


def build_spawn_pos(x: int, y: int, z: int) -> bytes:
    payload = write_varint(0x05) + pack_position(x, y, z)
    return frame(payload)


def build_pos_look(x, y, z, yaw, pitch) -> bytes:
    payload = bytearray()
    payload += write_varint(0x08)
    payload += struct.pack(">ddd", x, y, z)
    payload += struct.pack(">ff", yaw, pitch)
    payload += b"\x00"
    return frame(bytes(payload))


def build_spawn_player(entity_id: int, x: float, y: float, z: float, yaw: float) -> bytes:
    payload = bytearray()
    payload += write_varint(0x0C)
    payload += write_varint(entity_id)
    payload += bytes(16)  # uuid
    payload += struct.pack(">iii", int(x * 32), int(y * 32), int(z * 32))
    payload += bytes([int(yaw * 256 / 360) & 0xFF, 0])
    payload += struct.pack(">h", 0)
    payload += b"\x7f"  # empty metadata
    return frame(bytes(payload))


def build_spawn_mob(entity_id: int, mob_type: int, x: float, y: float, z: float, yaw: float) -> bytes:
    payload = bytearray()
    payload += write_varint(0x0F)
    payload += write_varint(entity_id)
    payload += bytes([mob_type])
    payload += struct.pack(">iii", int(x * 32), int(y * 32), int(z * 32))
    payload += bytes([0, int(yaw * 256 / 360) & 0xFF, 0])
    payload += struct.pack(">hhh", 0, 0, 0)
    payload += b"\x7f"
    return frame(bytes(payload))


def build_keepalive(ka_id: int) -> bytes:
    return frame(write_varint(0x00) + write_varint(ka_id))


def build_time(world_age: int, time_of_day: int) -> bytes:
    payload = write_varint(0x03) + struct.pack(">qq", world_age, time_of_day)
    return frame(payload)


def handle(conn: socket.socket, address, chunks: int, verbose: bool) -> None:
    print(f"[mock] client connected from {address}")
    # Handshake
    frame_bytes = read_frame(conn)
    proto = read_varint_bytes(frame_bytes, 0)
    print(f"[mock] handshake protocol={proto}")

    # Login start
    frame_bytes = read_frame(conn)
    name_len_shift = 1
    name_len = read_varint_bytes(frame_bytes, name_len_shift)
    start = name_len_shift + varint_size(name_len)
    username = frame_bytes[start : start + name_len].decode("utf-8", "replace")
    print(f"[mock] login start: {username!r}")

    # Login success (offline mode: no encryption, no compression)
    payload = write_varint(0x02) + pack_string("00000000-0000-0000-0000-000000000000") + pack_string(username)
    conn.sendall(frame(payload))

    entity_id = 42
    conn.sendall(build_join(entity_id, 1))
    conn.sendall(build_spawn_pos(8, 20, 8))
    conn.sendall(build_pos_look(8.5, 20.0, 8.5, 0.0, 0.0))
    conn.sendall(build_time(0, 6000))

    radius = chunks // 2
    for cx in range(-radius, radius + 1):
        for cz in range(-radius, radius + 1):
            conn.sendall(build_flat_chunk(cx, cz))
    print(f"[mock] sent {(radius * 2 + 1) ** 2} chunks")

    # A couple of entities so the client's entity pipeline has something to draw.
    conn.sendall(build_spawn_player(100, 12.5, 16.0, 8.5, 90.0))
    conn.sendall(build_spawn_mob(101, 54, 5.5, 16.0, 12.5, 180.0))   # zombie
    conn.sendall(build_spawn_mob(102, 92, 4.5, 16.0, 4.5, 45.0))     # cow
    print("[mock] spawned 1 player and 2 mobs")

    stop = threading.Event()

    def reader():
        counts = {}
        try:
            while not stop.is_set():
                data = read_frame(conn)
                pid = read_varint_bytes(data, 0)
                counts[pid] = counts.get(pid, 0) + 1
                if pid in (0x04, 0x06) and verbose:
                    off = varint_size(pid)
                    x, y, z = struct.unpack(">ddd", data[off : off + 24])
                    if counts[pid] <= 3 or counts[pid] % 20 == 0:
                        print(f"[mock] pos#{counts[pid]:<4} {x:8.3f} {y:8.3f} {z:8.3f}")
                if pid == 0x16:
                    print("[mock] client status packet")
        except (ConnectionError, OSError):
            pass
        finally:
            stop.set()
            summary = ", ".join(f"0x{k:02x}:{v}" for k, v in sorted(counts.items()))
            print(f"[mock] packets received -> {summary}")

    thread = threading.Thread(target=reader, daemon=True)
    thread.start()

    keepalive_id = 0
    while not stop.is_set():
        try:
            conn.sendall(build_keepalive(keepalive_id))
            keepalive_id += 1
            time.sleep(1.0)
        except OSError:
            break

    stop.set()
    thread.join(timeout=1.0)
    conn.close()
    print("[mock] connection closed")


def varint_size(value: int) -> int:
    size = 1
    while value >= 0x80:
        value >>= 7
        size += 1
    return size


def read_varint_bytes(buf: bytes, offset: int) -> int:
    value = 0
    shift = 0
    while True:
        b = buf[offset]
        offset += 1
        value |= (b & 0x7F) << shift
        if not b & 0x80:
            return value
        shift += 7


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=25599)
    parser.add_argument("--chunks", type=int, default=9)
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()

    server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    server.bind(("127.0.0.1", args.port))
    server.listen(1)
    print(f"[mock] listening on 127.0.0.1:{args.port}")

    while True:
        conn, address = server.accept()
        try:
            handle(conn, address, args.chunks, args.verbose)
        except (ConnectionError, OSError) as exc:
            print(f"[mock] connection ended: {exc}")


if __name__ == "__main__":
    main()
