# Adapted third-party crates

`eframe` and `egui-wgpu` 0.38.1 as published on crates.io (MIT OR Apache-2.0, by
Emil Ernerfeldt and the egui contributors, <https://github.com/emilk/egui>), changed
only to build with **wgpu 31**, which no egui release supports yet:

- `wgpu` dependency 30.0 → 31.0.1;
- the new `TextureDescriptor::texture_binding_view_dimension` field, set to `None`
  (the previous behaviour);
- `TextureFormat::is_srgb()`, removed in wgpu 31, replaced by a comparison with
  `remove_srgb_suffix()`;
- `Queue::submit()` now returns an `Option<SubmissionIndex>`, which the screenshot
  readback passes on to `Device::poll()`.

The root `Cargo.toml` selects them with `[patch.crates-io]`. When egui releases a
version based on wgpu 31, delete this folder and that section.
