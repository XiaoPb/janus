# Built-in orientation model

Original strapless smartwatch-style housing created for the Janus orientation widget. New orientation cards default to this model in Euler, acceleration/gravity and six-axis modes. Existing layouts without a model field retain the legacy cube, and the property selector still supports the cube or a custom OBJ.
This is an illustrative geometry model, not a manufacturer CAD file; it contains no external assets, logo or measured sensor information. The static digital face reads 10 over 24 in original broad geometric contours, switching color where the digits cross the lime/indigo division; the time and colors are purely illustrative, not device readings or a live clock.

The editable source is `smartwatch.sculta`. Recreate the OBJ or an optional GLB/respective screenshots using the official Sculta 0.6.0 CLI:

```
sculta eval --scene --unit mm --strict --smooth 50 --out smartwatch.obj --out smartwatch.glb --render smartwatch.png --view iso --size 900 --aa smartwatch.sculta
```

The 9.01 mm overall assembly (5.9 mm metal body, 1.54 mm curved front glass, 5.44 mm circular crown) and its thinner silver-titanium case and its black glass use curvature-continuous superellipse (n=4.8) profiles, a continuous 23-ring cubic-Bezier convex barrel sidewall, eased top/bottom fillets, and a shared C0/C1 metal-to-glass profile without an external bezel lip, shallow crown grip facets, and a 1.44 mm rounded rear sensor island with optical faces only 0.01 mm proud of the cover. The two display regions join without a gutter; the number outlines are geometry and have no font or texture dependencies. The built-in authored asset uses separate bounded geometry limits, while user-import limits remain unchanged. The exported corner normals retain distinct sharp material/part boundaries and smooth adjacent curved sections.

The application's fixed local coordinates are +X toward the crown, +Y toward the 12 o'clock side and +Z through the display. Janus embeds the geometry-only OBJ; Sculta and GLB are authoring conveniences and are not required by the application. The renderer selects physical material roles by authored object name, uses embedded angle-limited Sculta corner normals for smooth lighting, and applies its bounded depth raster; no renderer file reference is followed.

User-imported OBJ models share the same display coordinate frame and use the active theme accent rather than executing/loading referenced materials, scripts or textures. The normalized geometry is stored within the dashboard configuration so the original file is not needed on later loads. For responsive live display, select low-poly geometry: a maximum of 1 MiB, 2048 vertices, 1024 polygon faces and 8192 face indices per model; board-wide mesh and existing dashboard-file budgets also apply.
