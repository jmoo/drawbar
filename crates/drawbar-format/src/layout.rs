//! Body layouts as data.
//!
//! `#[bitbody]` generates an implementation of [`BodyLayout`] alongside the codec,
//! so a body's bit map exists once in the source and can be read at runtime by
//! anything that asks which bits a field owns. Nested bodies chain to their own
//! layouts, so the whole map is one recursive walk.

/// One field's placement: an inclusive bit range, MSB-first from byte 0 of the
/// body that declares it. For the file offset a hex dump shows, add the enclosing
/// placements and the container's body start (`0x2c` on a type-1 file, `0x18` on
/// a type-0).
#[derive(Clone)]
pub struct LayoutField {
    /// The field's registry path within its body, which is the field's name. A walker
    /// prefixes nested children with this path and a dot.
    pub path: &'static str,
    /// The field's Rust type, as written.
    pub ty: &'static str,
    pub lo: u32,
    pub hi: u32,
    /// The nested body's own layout, for an `#[at]` field; `None` for a leaf.
    pub nested: Option<fn() -> &'static [LayoutField]>,
}

/// A structure whose bit map is declared once, by `#[bitbody]`.
pub trait BodyLayout {
    /// Every placed field, in declaration order. Bits no field claims are
    /// preserved by the codec but have no entry here, since they have no name.
    fn layout() -> &'static [LayoutField];
}

impl std::fmt::Debug for LayoutField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.nested.is_some() {
            write!(
                f,
                "{} bytes {:#04x}..{:#04x} ({})",
                self.path,
                self.lo / 8,
                (self.hi + 1) / 8,
                self.ty,
            )
        } else {
            write!(
                f,
                "{} bits {}..={} ({})",
                self.path, self.lo, self.hi, self.ty
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cbin::{self, Cbin, Header};
    use crate::fields::{ControlKind, FieldError, FieldValue, Unit};
    use drawbar_bits_derive::bitbody;
    use std::io::Cursor;

    /// A nested body: one flag, the rest of its two bytes unclaimed.
    #[bitbody(2)]
    struct Inner {
        #[bits(0..=0)]
        pub flag: bool,
        #[bits(4..=11)]
        pub level: u8,
    }

    /// A body exercising both placements: a private leaf word, a nested body,
    /// and a public leaf, with unclaimed bits in between.
    #[bitbody(6)]
    struct Outer {
        #[bits(0..=15)]
        word: u16,

        #[at(0x02..0x04)]
        pub inner: Inner,

        #[bits(40..=47)]
        pub level: u8,
    }

    fn body() -> Outer {
        let mut b = Outer::try_from([0xab, 0xcd, 0x0f, 0xf0, 0xff, 0x00]).unwrap();
        b.word = 0x0102;
        b.inner.level = 0x55;
        b.level = 7;
        b
    }

    /// Both placement kinds serve both directions, and unclaimed bits survive at
    /// every level.
    #[test]
    fn the_codec_is_the_declaration() {
        let raw = <[u8; 6]>::from(&body());
        // Claimed fields change; inner and outer unclaimed bits are unchanged.
        assert_eq!(raw, [0x01, 0x02, 0x05, 0x50, 0xff, 0x07]);
        let back = Outer::try_from(raw).unwrap();
        assert_eq!(back.word, 0x0102);
        assert_eq!(back.inner.level, 0x55);
        assert_eq!(back.level, 7);
    }

    /// A new body takes every leaf's default and keeps the seed in the bits no field
    /// claims, a nested body's own included.
    #[test]
    fn a_blank_body_seeds_only_the_bits_no_field_claims() {
        let raw = <[u8; 6]>::from(&Outer::blank([0xff, 0xff, 0xff, 0xf5, 0xa5, 0xff]));
        assert_eq!(raw, [0x00, 0x00, 0x70, 0x05, 0xa5, 0x00]);
        assert_eq!(<[u8; 6]>::from(&Outer::default()), [0; 6]);
    }

    /// The generated `Body` impl carries a bitbody through the container in both
    /// generations.
    #[test]
    fn a_bitbody_rides_the_container() {
        for generation in [cbin::Generation::V1, cbin::Generation::V0] {
            let mut header = Header::new("tstb", (2, 5), 7);
            header.generation = generation;
            let file = Cbin {
                header,
                body: body(),
            };
            let mut bytes = Cursor::new(Vec::new());
            file.write_to(&mut bytes).unwrap();
            let mut bytes = Cursor::new(bytes.into_inner());
            let back: Cbin<Outer> = cbin::read(&mut bytes, "tstb").unwrap();
            assert_eq!(back.header.slot(), (2, 5));
            assert_eq!(<[u8; 6]>::from(&back.body), <[u8; 6]>::from(&body()));
        }
    }

    /// Paths: a nested field prefixes its children with its own name, a leaf
    /// registers under its bare name, and private fields stay unregistered.
    #[test]
    fn paths_recurse_through_nested_bodies() {
        let b = body();
        let paths: Vec<String> = b.fields().into_iter().map(|f| f.path).collect();
        assert_eq!(paths, ["inner.flag", "inner.level", "level"]);

        let mut b = body();
        b.set_field("inner.level", "3").unwrap();
        assert_eq!(b.inner.level, 3);
        // ⚠️ `level` and `inner.level` are different fields: the bare name is the
        // outer leaf.
        b.set_field("level", "9").unwrap();
        assert_eq!(b.level, 9);
        assert_eq!(b.inner.level, 3);
        assert!(b.set_field("word", "1").is_err(), "private is not a path");
    }

    /// A body whose names carry the two relations the derive binds: a morph slot beside
    /// its parameter, a drawbar with a rank, and an orphan of each.
    #[bitbody(6)]
    struct Named {
        #[bits(0..=6)]
        pub volume: crate::components::Level,
        #[bits(7..=14)]
        pub volume_wheel: crate::components::MorphTarget,
        #[bits(15..=22)]
        pub absent_wheel: crate::components::MorphTarget,
        #[bits(23..=26)]
        pub drawbar_4: crate::components::Drawbar,
        #[bits(27..=30)]
        pub bar: crate::components::Drawbar,
        #[bits(31..=38)]
        #[morphs(volume)]
        pub misnamed_wheel: crate::components::MorphTarget,
    }

    /// A morph slot binds its parameter by name, only where the body registers one, and
    /// a `…_N` drawbar takes its rank from its name. Neither reaches a field whose type
    /// has no use for it, and `#[morphs]` binds where the name says nothing.
    #[test]
    fn a_name_binds_a_morph_slot_and_places_a_drawbar() {
        let specs = Named::field_specs();
        let of = |name: &str| specs.iter().find(|s| s.name == name).expect(name).control;

        assert_eq!(
            of("volume_wheel"),
            ControlKind::Morph { of: Some("volume") }
        );
        // Nothing named `absent` in this body, so the slot stands alone.
        assert_eq!(of("absent_wheel"), ControlKind::Morph { of: None });
        assert_eq!(
            of("misnamed_wheel"),
            ControlKind::Morph { of: Some("volume") }
        );
        let drawbar = <crate::components::Drawbar as crate::bits::Packed>::CONTROL;
        assert_eq!(of("drawbar_4"), drawbar.ranked(4));
        assert_eq!(of("bar"), drawbar);
        // The knob a morph slot is named after is untouched by the binding.
        assert_eq!(of("volume"), ControlKind::Knob(Unit::Panel10));
    }

    /// The layout publishes every placement, including the unregistered word, and a
    /// nested entry chains to the nested body's own layout.
    #[test]
    fn the_layout_is_readable_as_data() {
        let fields = Outer::layout();
        let rendered: Vec<String> = fields.iter().map(|f| format!("{f:?}")).collect();
        assert_eq!(
            rendered,
            [
                "word bits 0..=15 (u16)",
                "inner bytes 0x02..0x04 (Inner)",
                "level bits 40..=47 (u8)",
            ],
        );

        let nested = fields[1].nested.expect("inner is nested");
        let rendered: Vec<String> = nested().iter().map(|f| format!("{f:?}")).collect();
        assert_eq!(
            rendered,
            ["flag bits 0..=0 (bool)", "level bits 4..=11 (u8)"]
        );
    }

    /// Each registered field reports its path, placement, the bits it was read with, the
    /// bits its value writes, and its value, in declaration order through the nested body.
    #[test]
    fn a_field_value_reports_what_was_read_and_what_would_be_written() {
        let value = |name: &str, placement, raw, bits, value: &str| FieldValue {
            name: name.to_string(),
            placement,
            raw,
            bits,
            value: value.to_string(),
        };
        // `inner` was read from 0x0f 0xf0: flag clear, level 0xff. `level` was read as 0.
        assert_eq!(
            body().field_values(),
            [
                value("inner.flag", "0..=0", 0, 0, "false"),
                value("inner.level", "4..=11", 0xff, 0x55, "85"),
                value("level", "40..=47", 0, 7, "7"),
            ],
        );
        let listed: Vec<_> = body()
            .fields()
            .into_iter()
            .map(|f| (f.path, f.value, f.display))
            .collect();
        assert_eq!(listed[1], ("inner.level".into(), "85".into(), "85".into()));
    }

    #[test]
    fn a_field_spec_carries_its_width_and_legal_values() {
        let specs = Outer::field_specs();
        let summary: Vec<_> = specs
            .iter()
            .map(|s| (s.name.as_str(), s.placement, s.width, s.control))
            .collect();
        assert_eq!(
            summary,
            [
                ("inner.flag", "0..=0", 1, ControlKind::Toggle),
                ("inner.level", "4..=11", 8, ControlKind::Number),
                ("level", "40..=47", 8, ControlKind::Number),
            ],
        );
        assert_eq!((specs[0].legal)(), ["false", "true"]);
        let levels = (specs[2].legal)();
        assert_eq!(
            (levels.len(), levels[0].as_str(), levels[255].as_str()),
            (256, "0", "255")
        );
    }

    /// A refusal names the body that lacks the path, or the field and the values it takes.
    #[test]
    fn a_refused_set_names_the_body_or_the_field() {
        let mut b = body();
        let unknown = |panel, name: &str| FieldError::UnknownField {
            panel,
            name: name.to_string(),
        };
        assert_eq!(
            b.set_field("nonesuch", "1"),
            Err(unknown("Outer", "nonesuch"))
        );
        assert_eq!(
            b.set_field("level.x", "1"),
            Err(unknown("Outer", "level.x"))
        );
        assert_eq!(
            b.set_field("inner.nonesuch", "1"),
            Err(unknown("Inner", "nonesuch"))
        );
        assert_eq!(
            b.set_field("inner.flag", "maybe"),
            Err(FieldError::BadValue {
                field: "flag",
                given: "maybe".to_string(),
                legal: vec!["false".to_string(), "true".to_string()],
            }),
        );
    }
}
