# Offline physical basemap data

Made with Natural Earth. Free public-domain vector and raster map data:
https://www.naturalearthdata.com/about/terms-of-use/

These embedded files carry **physical land polygons only**, including major
islands and polygon holes. They contain no street map, administrative boundary,
place name, traffic information, or user/device location. Janus uses a north-up,
local equirectangular approximation, regional 1:50m data, and 1:110m data for broad
views. Coastlines and small islands are generalized; the map is not suitable
for navigation, surveying, or identifying streets/buildings. No runtime network
access is used. Attribution is shown on the GPS dashboard.

## Provenance

Source geometry was downloaded from Natural Earth's official data server
and the actual archive VERSION.txt files both report 4.1.0. Archive hashes
refer to the complete download, not only the SHP file.

| Scale | Official data ZIP | ZIP SHA-256 | Packed polygons / rings / vertices |
| --- | --- | --- | --- |
| 1:110m | [ne_110m_land.zip](https://naturalearth.s3.amazonaws.com/110m_physical/ne_110m_land.zip) | `1926c621afd6ac67c3f36639bb1236134a48d82226dc675d3e3df53d02d2a3de` | 127 / 128 / 5007 |
| 1:50m | [ne_50m_land.zip](https://naturalearth.s3.amazonaws.com/50m_physical/ne_50m_land.zip) | `0b8e670cf80dce9cbebe2a193bc44ba5602758c22e1fa603980553646d7ff162` | 1420 / 1422 / 59247 |

Official layer descriptions:
- https://www.naturalearthdata.com/downloads/110m-physical-vectors/110m-land/
- https://www.naturalearthdata.com/downloads/50m-physical-vectors/50m-land/

## Reproduce

Extract the archives and run the included standalone Python geometry packer:

```sh
python pack_land.py ne_110m_land.shp ne_110m_land.bin
python pack_land.py ne_50m_land.shp ne_50m_land.bin
```

The packer preserves polygon/ring order and winding, drops only consecutive
duplicate quantized vertices and redundant closing vertices, and quantizes
coordinates to signed 1/100000 degree integers. The output is little-endian:
magic NEL1, u32 polygon count, then each polygon's u32 ring count, each ring's
u32 vertex count, then pairs of i32 longitude / i32 latitude. No attributes are
included. The packed files are embedded at compile time.

Expected SHA-256:
- ne_110m_land.bin: `9facd5659ef356efcdc494ce3f80e00208e1657011d91fade45ae98e168d221c` (41,084 bytes)
- ne_50m_land.bin: `922d299a2ffe0079c9cb94e5eeaeb2a0a9f7bcc72a6756878bd8cc97a1f625fd` (485,352 bytes)
