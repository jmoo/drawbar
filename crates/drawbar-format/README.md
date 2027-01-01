# drawbar-format

**Read and write keyboard sound files from Rust, byte for byte.**

- Programs, live slots, songs, settings, sample instruments, piano libraries
  and the bundles that carry them.
- What you read, you can write back unchanged. Anything the library does not yet
  decode is kept as raw bytes, and every editable field is checked to move no
  other bit.
- Every decoded field can be listed and set by its path.
- WAVs of any PCM or float encoding, with the regions and loops that mark strokes,
  and a take module that cuts a recorded take, or a folder of recordings, into a piano
  library's strokes.
- No I/O of its own beyond `Read`, `Seek` and `Write`, so it builds anywhere
  `std` does, including the browser.

## Usage

`from_path` and `from_stream` detect the format and return an `Entity`. Decoded
fields read as struct fields:

```rust
use drawbar_format::{from_path, Entity, Program};
use drawbar_format::bank::Item; // for `.location()`
use drawbar_format::formats::ne5::OrganModel;

let entity = from_path("patch.ne5p")?;

if let Entity::Program(Program::Electro5(p)) = entity {
    // `p` is the CBIN header plus the decoded body, and derefs to the body.
    println!("location: {:?}", p.location());
    println!("gain: {:?}", p.center_panel.gain);

    let preset = p.organ_panel.preset(OrganModel::B3);
    println!("B3 drawbars: {:?}", p.organ_panel.drawbars(OrganModel::B3, preset));
}
```

Every layout also has a field registry, so any field can be set by its path:

```rust
use drawbar_format::{from_path, to_bytes};

let mut entity = from_path("patch.ne5p")?;
if let Some(registry) = entity.registry_mut() {
    registry.set_field("center_panel.gain", "96")?;
}
std::fs::write("out.ne5p", to_bytes(&entity)?)?;
```

## Learn more

- The [`formats` module](https://docs.rs/drawbar-format/latest/drawbar_format/formats/)
  on docs.rs lists every supported file and how far its support goes, and the
  [crate documentation](https://docs.rs/drawbar-format) lists its features.
- [File formats](../../docs/src/reference/file-formats.md) in the guide explains
  the support tiers and the registry.
- [Testing](../../docs/src/reference/testing.md) explains what the fixture sweep
  and the private corpus prove, and
  [Building from source](../../docs/src/reference/building.md) how to run it.

## Disclaimer

Not affiliated with, authorized, or endorsed by Clavia DMI AB. "Nord", "Clavia",
and "Electro" are trademarks of Clavia DMI AB, used here only to identify the
hardware these formats come from. All reverse engineering is of files produced by
Nord hardware, for interoperability.
