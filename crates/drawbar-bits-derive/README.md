# drawbar-bits-derive

The proc-macro behind [`drawbar-format`](https://crates.io/crates/drawbar-format):
`#[bitbody(LEN)]` declares a bit-mapped binary structure once, leaf values at
bit ranges and nested bodies at byte ranges, and generates the byte-array
conversions both ways, leaving unclaimed bits untouched through a re-encode.

**Do not depend on this crate directly.** The generated code names `drawbar-format`
internals (`crate::bits`, `crate::cbin`, …), so the macro only expands correctly
inside that crate; it is published only because crates.io requires it. Depend on
`drawbar-format`, which pins the exact matching version.

## Disclaimer

Not affiliated with, authorized, or endorsed by Clavia DMI AB. "Nord", "Clavia",
and "Electro" are trademarks of Clavia DMI AB, used here only to identify the
hardware these formats come from. All reverse engineering is of files produced by
Nord hardware, for interoperability.
