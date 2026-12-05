//! Console textures the card can sample where the title put them: the
//! console's GFX10.3 `SW_4KB_D` / `SW_64KB_D` with 64- and 128-bit elements
//! (every BC format) are laid out byte for byte as GFX11 `SW_4KB_D` /
//! `SW_64KB_D` and GFX12 `4KB_2D` / `64KB_2D` (addrlib's patterns; on the card:
//! `tools/probes/inplace` S10F and S10BC). A patched RADV makes an image in
//! that mode (`VK_IMAGE_CREATE_FORCE_*_BIT_RADV`, `radv_um.h`). `_S` modes,
//! the library's pick (0, `SW_4KB_S` here) and 8/16/32-bit elements keep the
//! host copy.

use crate::texture::{Dimension, Swizzle, Texture, TextureDesc};

/// The forced mode an image is created in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forced {
    /// The console's `SW_4KB_D` (`VK_IMAGE_CREATE_FORCE_4KB_2D_BIT_RADV`).
    Kb4,
    /// The console's `SW_64KB_D` (`VK_IMAGE_CREATE_FORCE_64KB_2D_BIT_RADV`).
    Kb64,
}

/// What a placed texture's description says.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub dimension: Dimension,
    pub width: u32,
    pub height: u32,
    pub depth_or_array: u32,
    /// 0: the full chain.
    pub mips: u32,
    /// DXGI format number.
    pub format: u32,
    pub samples: u32,
    /// 0x100 | console swizzle mode (0: the library's pick, 1: linear).
    pub layout: u32,
    /// D3D12 resource flags.
    pub flags: u32,
}

/// How to make an image that reads the title's bytes in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick {
    pub mode: Forced,
    /// `VkFormat` of the image (UNORM/UFLOAT member of the format's class).
    pub vk_format: u32,
    /// DXGI typeless format of the D3D12 resource, so UNORM and SRGB views both fit.
    pub typeless: u32,
    /// Mip levels, resolved (never 0).
    pub mips: u32,
    /// Bytes of the whole chain on the console.
    pub size: u64,
    pub alignment: u64,
}

/// `VkImageCreateFlags` bit the patched RADV reads (`radv_um.h`).
pub fn force_flag(mode: Forced) -> u32 {
    match mode {
        Forced::Kb4 => 0x2000_0000,
        Forced::Kb64 => 0x4000_0000,
    }
}

/// The cache key of a placed texture: words 1 and 13 of its description
/// are the title's stack filler (as `resource::texture_at` treats them).
pub fn key(address: u64, desc: &[u32; 14]) -> (u64, [u32; 14]) {
    let mut k = *desc;
    k[1] = 0;
    k[13] = 0;
    (address, k)
}

/// A family of formats, for `VICTORY_TEX_IN_PLACE_FORMATS` (bit per family).
pub fn family(dxgi: u32) -> Option<u32> {
    Some(match dxgi {
        70..=72 => 1 << 0,  // bc1
        73..=75 => 1 << 1,  // bc2
        76..=78 => 1 << 2,  // bc3
        79..=81 => 1 << 3,  // bc4
        82..=84 => 1 << 4,  // bc5
        94..=96 => 1 << 5,  // bc6
        97..=99 => 1 << 6,  // bc7
        _ => return None,
    })
}

/// `bc1,bc3,…` (or `all`) to a family mask; unknown names are ignored, an
/// empty or absent value is every family.
pub fn families(list: Option<&str>) -> u32 {
    const ALL: u32 = (1 << 7) - 1;
    let Some(list) = list.map(str::trim).filter(|l| !l.is_empty()) else {
        return ALL;
    };
    list.split(',').fold(0, |mask, name| {
        mask | match name.trim().to_ascii_lowercase().as_str() {
            "bc1" => 1 << 0,
            "bc2" => 1 << 1,
            "bc3" => 1 << 2,
            "bc4" => 1 << 3,
            "bc5" => 1 << 4,
            "bc6" | "bc6h" => 1 << 5,
            "bc7" => 1 << 6,
            "all" => ALL,
            _ => 0,
        }
    })
}

/// DXGI BC format → (`VkFormat`, DXGI typeless).
pub fn bc(dxgi: u32) -> Option<(u32, u32)> {
    Some(match dxgi {
        70..=72 => (133, 70), // BC1_RGBA_UNORM_BLOCK
        73..=75 => (135, 73), // BC2_UNORM_BLOCK
        76..=78 => (137, 76), // BC3_UNORM_BLOCK
        79 | 80 => (139, 79), // BC4_UNORM_BLOCK
        81 => (140, 79),      // BC4_SNORM_BLOCK
        82 | 83 => (141, 82), // BC5_UNORM_BLOCK
        84 => (142, 82),      // BC5_SNORM_BLOCK
        94 | 95 => (143, 94), // BC6H_UFLOAT_BLOCK
        96 => (144, 94),      // BC6H_SFLOAT_BLOCK
        97..=99 => (145, 97), // BC7_UNORM_BLOCK
        _ => return None,
    })
}

/// A cheap first look at a placed texture's description words (the
/// title's `D3D12_RESOURCE_DESC`, see [`key`]): `false` for everything
/// [`pick`] would refuse for its kind, without working out a layout.
pub fn candidate(desc: &[u32; 14]) -> bool {
    desc[0] == 3
        && matches!(desc[11], 0x106 | 0x10a)
        && bc(desc[8]).is_some()
        && desc[7] & 0xffff == 1
        && desc[9] <= 1
        && desc[12] & 0x7 == 0
}

/// A DXGI typeless BC format: not one a view can read through.
pub fn is_typeless_bc(dxgi: u32) -> bool {
    matches!(dxgi, 70 | 73 | 76 | 79 | 82 | 94 | 97)
}

/// `Some` if the card can sample this texture where the title put it.
pub fn pick(s: &Shape) -> Option<Pick> {
    const WRITABLE: u32 = 0x1 | 0x2 | 0x4; // render target, depth, unordered access
    if s.dimension != Dimension::Tex2d || s.depth_or_array != 1 || s.samples > 1 || s.flags & WRITABLE != 0 {
        return None;
    }
    let (mode, swizzle) = match s.layout {
        0x106 => (Forced::Kb4, Swizzle::SW_4KB_D),
        0x10a => (Forced::Kb64, Swizzle::SW_64KB_D),
        _ => return None,
    };
    let (vk_format, typeless) = bc(s.format)?;
    let t = Texture::new(&TextureDesc {
        dimension: Dimension::Tex2d,
        width: s.width,
        height: s.height,
        depth_or_array: 1,
        mips: s.mips,
        format: s.format,
        samples: 1,
        swizzle,
    })
    .ok()?;
    let layout = &t.planes.first()?.layout;
    Some(Pick {
        mode,
        vk_format,
        typeless,
        mips: u32::try_from(layout.mips.len()).ok()?,
        size: t.size,
        alignment: t.alignment,
    })
}

/// What a console `SW_4KB_S` texture needs to be served by a `SW_4KB_D`
/// image its bytes are permuted into (`VICTORY_TEX_PERMUTE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permuted {
    pub vk_format: u32,
    pub typeless: u32,
    pub mips: u32,
    /// Bytes of the whole chain (the same in `SW_4KB_S` and `SW_4KB_D`).
    pub size: u64,
    pub alignment: u64,
    /// log2 of the element (block) size: 3 (BC1, BC4) or 4 (the other BC).
    pub element_log2: u32,
}

/// A cheap first look, as [`candidate`], for the mode-5 textures: the
/// library's pick (0, `SW_4KB_S` for a 2D texture without target, depth or
/// unordered access) or `SW_4KB_S` itself.
pub fn permute_candidate(desc: &[u32; 14]) -> bool {
    desc[0] == 3
        && matches!(desc[11], 0 | 0x105)
        && bc(desc[8]).is_some()
        && desc[7] & 0xffff == 1
        && desc[9] <= 1
        && desc[12] & 0x7 == 0
}

/// `Some` if this mode-5 texture can be served by a permuted `SW_4KB_D` image.
pub fn pick_permuted(s: &Shape) -> Option<Permuted> {
    const WRITABLE: u32 = 0x1 | 0x2 | 0x4;
    if s.dimension != Dimension::Tex2d || s.depth_or_array != 1 || s.samples > 1 || s.flags & WRITABLE != 0 {
        return None;
    }
    if !matches!(s.layout, 0 | 0x105) {
        return None;
    }
    let (vk_format, typeless) = bc(s.format)?;
    let make = |swizzle| {
        Texture::new(&TextureDesc {
            dimension: Dimension::Tex2d,
            width: s.width,
            height: s.height,
            depth_or_array: 1,
            mips: s.mips,
            format: s.format,
            samples: 1,
            swizzle,
        })
        .ok()
    };
    let (from, to) = (make(Swizzle::SW_4KB_S)?, make(Swizzle::SW_4KB_D)?);
    if from.size != to.size || from.alignment != to.alignment {
        return None;
    }
    let layout = &from.planes.first()?.layout;
    let element_log2 = layout.desc.element_bytes.trailing_zeros();
    if !matches!(element_log2, 3 | 4) {
        return None;
    }
    Some(Permuted {
        vk_format,
        typeless,
        mips: u32::try_from(layout.mips.len()).ok()?,
        size: from.size,
        alignment: from.alignment,
        element_log2,
    })
}

/// Where element slot `slot` of a 256-byte micro-block of `SW_4KB_S` lies in
/// the same micro-block of `SW_4KB_D` (`element_log2` 3: 32 slots, 4: 16).
/// The shader (`tex_permute.rs`) computes the same.
pub fn s_to_d_slot(slot: u32, element_log2: u32) -> u32 {
    if element_log2 == 3 {
        (slot & 3) | ((slot >> 3) & 1) << 2 | ((slot >> 4) & 1) << 3 | ((slot >> 2) & 1) << 4
    } else {
        ((slot >> 2) & 1) | (slot & 1) << 1 | ((slot >> 3) & 1) << 2 | ((slot >> 1) & 1) << 3
    }
}

/// [`s_to_d_slot`] on a byte offset (an element's first byte).
pub fn s_to_d_offset(offset: u64, element_log2: u32) -> u64 {
    let slot = ((offset & 255) >> element_log2) as u32;
    (offset & !255) | u64::from(s_to_d_slot(slot, element_log2)) << element_log2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(layout: u32, format: u32, w: u32, h: u32) -> Shape {
        Shape {
            dimension: Dimension::Tex2d,
            width: w,
            height: h,
            depth_or_array: 1,
            mips: 0,
            format,
            samples: 1,
            layout,
            flags: 0,
        }
    }

    #[test]
    fn pick_takes_d_modes_of_bc() {
        let p = pick(&shape(0x10a, 71, 1024, 1024)).unwrap();
        assert_eq!(p.mode, Forced::Kb64);
        assert_eq!((p.vk_format, p.typeless, p.mips), (133, 70, 11));
        let p = pick(&shape(0x106, 98, 512, 256)).unwrap();
        assert_eq!(p.mode, Forced::Kb4);
        assert_eq!((p.vk_format, p.typeless), (145, 97));
    }

    #[test]
    fn pick_size_is_the_console_size() {
        // 1024² BC1, full chain, 4 KiB blocks: 512+128+32+8 KiB and one tail block.
        let p = pick(&shape(0x106, 71, 1024, 1024)).unwrap();
        assert_eq!(p.size, 700_416);
        assert_eq!(p.alignment, 4096);
    }

    #[test]
    fn pick_refuses_s_modes_and_default() {
        assert!(pick(&shape(0x105, 71, 1024, 1024)).is_none());
        assert!(pick(&shape(0x109, 71, 1024, 1024)).is_none());
        assert!(pick(&shape(0, 71, 1024, 1024)).is_none());
    }

    #[test]
    fn pick_refuses_non_bc() {
        assert!(pick(&shape(0x10a, 28, 1024, 1024)).is_none()); // R8G8B8A8_UNORM
        assert!(pick(&shape(0x10a, 10, 1024, 1024)).is_none()); // R16G16B16A16_FLOAT
    }

    #[test]
    fn pick_refuses_writable() {
        for flags in [1, 2, 4] {
            let mut s = shape(0x10a, 71, 1024, 1024);
            s.flags = flags;
            assert!(pick(&s).is_none(), "flags {flags}");
        }
    }

    #[test]
    fn pick_refuses_arrays_3d_msaa() {
        let mut s = shape(0x10a, 71, 256, 256);
        s.depth_or_array = 6;
        assert!(pick(&s).is_none());
        let mut s = shape(0x10a, 71, 256, 256);
        s.dimension = Dimension::Tex3d;
        assert!(pick(&s).is_none());
        let mut s = shape(0x10a, 71, 256, 256);
        s.samples = 4;
        assert!(pick(&s).is_none());
    }

    #[test]
    fn every_bc_format_maps() {
        let want = [
            (70, 133, 70), (71, 133, 70), (72, 133, 70),
            (73, 135, 73), (74, 135, 73), (75, 135, 73),
            (76, 137, 76), (77, 137, 76), (78, 137, 76),
            (79, 139, 79), (80, 139, 79), (81, 140, 79),
            (82, 141, 82), (83, 141, 82), (84, 142, 82),
            (94, 143, 94), (95, 143, 94), (96, 144, 94),
            (97, 145, 97), (98, 145, 97), (99, 145, 97),
        ];
        for (dxgi, vk, typeless) in want {
            assert_eq!(bc(dxgi), Some((vk, typeless)), "dxgi {dxgi}");
        }
    }

    #[test]
    fn in_place_key_ignores_filler() {
        let mut a = [0u32; 14];
        a[0] = 3;
        a[4] = 1024;
        a[11] = 0x10a;
        let mut b = a;
        b[1] = 0xdead;
        b[13] = 0xbeef;
        assert_eq!(key(0x1000, &a), key(0x1000, &b));
        let mut more_mips = a;
        more_mips[7] = 1 | 11 << 16;
        assert_ne!(key(0x1000, &a), key(0x1000, &more_mips));
    }

    fn words(layout: u32, format: u32) -> [u32; 14] {
        let mut d = [0u32; 14];
        d[0] = 3; // Texture2D
        d[4] = 1024;
        d[6] = 1024;
        d[7] = 1 | 11 << 16;
        d[8] = format;
        d[9] = 1;
        d[11] = layout;
        d
    }

    #[test]
    fn candidate_takes_what_pick_may_take() {
        assert!(candidate(&words(0x10a, 71)));
        assert!(candidate(&words(0x106, 98)));
    }

    #[test]
    fn candidate_turns_away_the_rest_without_layout_work() {
        assert!(!candidate(&words(0x105, 71)), "_S");
        assert!(!candidate(&words(0x10a, 28)), "not BC");
        let mut d = words(0x10a, 71);
        d[12] = 4;
        assert!(!candidate(&d), "unordered access");
        let mut d = words(0x10a, 71);
        d[7] = 6 | 11 << 16;
        assert!(!candidate(&d), "array");
        let mut d = words(0x10a, 71);
        d[0] = 4;
        assert!(!candidate(&d), "3D");
        let mut d = words(0x10a, 71);
        d[9] = 4;
        assert!(!candidate(&d), "MSAA");
    }

    #[test]
    fn typeless_formats_are_known() {
        for t in [70, 73, 76, 79, 82, 94, 97] {
            assert!(is_typeless_bc(t), "{t}");
        }
        for f in [71, 72, 98, 99, 83, 0] {
            assert!(!is_typeless_bc(f), "{f}");
        }
    }

    #[test]
    fn families_parse() {
        assert_eq!(families(None), 0x7f);
        assert_eq!(families(Some("")), 0x7f);
        assert_eq!(families(Some("bc1")), 1);
        assert_eq!(families(Some("BC1, bc7")), 1 | 1 << 6);
        assert_eq!(families(Some("nope")), 0);
        assert_eq!(families(Some("all")), 0x7f);
    }

    #[test]
    fn every_bc_has_a_family() {
        for dxgi in [70, 71, 72, 73, 76, 79, 81, 82, 84, 94, 96, 97, 99] {
            assert!(family(dxgi).is_some(), "{dxgi}");
        }
        assert_eq!(family(28), None);
    }

    #[test]
    fn mode_10_is_forced_64kb_and_size_is_the_layouts() {
        let p = pick(&shape(0x10a, 71, 1024, 1024)).unwrap();
        assert_eq!(p.mode, Forced::Kb64);
        assert_eq!(p.alignment, 65536);
        let t = Texture::new(&TextureDesc { dimension: Dimension::Tex2d, width: 1024, height: 1024,
            depth_or_array: 1, mips: 0, format: 71, samples: 1, swizzle: Swizzle::SW_64KB_D }).unwrap();
        assert_eq!(p.size, t.size);
    }

    #[test]
    fn s_to_d_slots_are_the_probes_tables() {
        let p8: Vec<u32> = (0..32).map(|s| s_to_d_slot(s, 3)).collect();
        assert_eq!(p8, [0, 1, 2, 3, 16, 17, 18, 19, 4, 5, 6, 7, 20, 21, 22, 23, 8, 9, 10, 11, 24, 25, 26, 27, 12, 13, 14, 15, 28, 29, 30, 31]);
        let p16: Vec<u32> = (0..16).map(|s| s_to_d_slot(s, 4)).collect();
        assert_eq!(p16, [0, 2, 8, 10, 1, 3, 9, 11, 4, 6, 12, 14, 5, 7, 13, 15]);
    }

    #[test]
    fn s_to_d_offset_matches_the_layouts() {
        use crate::texture::{Desc, Layout};
        for (format, log2) in [(71u32, 3u32), (98, 4)] {
            for (w, h) in [(64u32, 64u32), (1000, 600), (4096, 1024), (8, 8)] {
                let t = |swizzle| {
                    Texture::new(&TextureDesc { dimension: Dimension::Tex2d, width: w, height: h, depth_or_array: 1,
                        mips: 0, format, samples: 1, swizzle }).unwrap()
                };
                let (s, d) = (t(Swizzle::SW_4KB_S), t(Swizzle::SW_4KB_D));
                let (ls, ld): (&Layout, &Layout) = (&s.planes[0].layout, &d.planes[0].layout);
                let _: &Desc = &ls.desc;
                for (mip, m) in ls.mips.iter().enumerate() {
                    for y in 0..m.height {
                        for x in 0..m.width {
                            let os = ls.offset(mip as u32, x, y, 0).unwrap();
                            let od = ld.offset(mip as u32, x, y, 0).unwrap();
                            assert_eq!(s_to_d_offset(os, log2), od, "{format} {w}x{h} mip {mip} ({x},{y})");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pick_permuted_takes_mode_5_and_default() {
        let p = pick_permuted(&shape(0x105, 71, 1024, 1024)).unwrap();
        assert_eq!(p.element_log2, 3);
        assert!(pick_permuted(&shape(0, 98, 512, 256)).is_some());
        assert!(pick_permuted(&shape(0x10a, 71, 1024, 1024)).is_none());
        assert!(permute_candidate(&words(0x105, 71)));
        assert!(permute_candidate(&words(0, 71)));
        assert!(!permute_candidate(&words(0x10a, 71)));
    }
}
