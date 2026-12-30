"""Pack official Natural Earth Polygon SHP into a compact, deterministic binary.

Usage: python pack_land.py ne_50m_land.shp ne_50m_land.bin
No third-party dependencies. Only geometry is retained.
"""
import hashlib
import pathlib
import struct
import sys

source = pathlib.Path(sys.argv[1])
target = pathlib.Path(sys.argv[2])
raw = source.read_bytes()
assert struct.unpack_from(">i", raw, 0)[0] == 9994
assert struct.unpack_from("<i", raw, 32)[0] == 5
offset = 100
polygons = []
while offset < len(raw):
    _, length = struct.unpack_from(">ii", raw, offset)
    data = raw[offset + 8 : offset + 8 + length * 2]
    offset += 8 + length * 2
    assert struct.unpack_from("<i", data)[0] == 5
    ring_count, point_count = struct.unpack_from("<ii", data, 36)
    starts = struct.unpack_from(f"<{ring_count}i", data, 44) + (point_count,)
    rings = []
    for a, b in zip(starts, starts[1:]):
        points = []
        for i in range(a, b):
            lon, lat = struct.unpack_from("<dd", data, 44 + ring_count * 4 + i * 16)
            assert -180.001 <= lon <= 180.001 and -90.001 <= lat <= 90.001
            point = (round(max(-180., min(180., lon)) * 100_000),
                     round(max(-90., min(90., lat)) * 100_000))
            if not points or points[-1] != point:
                points.append(point)
        if len(points) > 1 and points[0] == points[-1]:
            points.pop()
        if len(points) >= 3:
            rings.append(points)
    if rings:
        polygons.append(rings)

out = bytearray(b"NEL1") + struct.pack("<I", len(polygons))
for rings in polygons:
    out += struct.pack("<I", len(rings))
    for points in rings:
        out += struct.pack("<I", len(points))
        for point in points:
            out += struct.pack("<ii", *point)
target.write_bytes(out)
print(f"{len(polygons)} polygons, {sum(len(p) for p in polygons)} rings, "
      f"{sum(len(r) for p in polygons for r in p)} vertices, {len(out)} bytes")
print(hashlib.sha256(out).hexdigest())
