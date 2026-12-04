use victory_formats::texture::{Desc, Dimension, Layout, Swizzle};

fn desc(w: u32, h: u32, eb: u32, swizzle: Swizzle) -> Desc {
    let mips = 32 - w.max(h).leading_zeros();
    Desc { dimension: Dimension::Tex2d, width: w, height: h, depth: 1, mips,
           element_bytes: eb, block: 1, samples: 1, swizzle }
}

#[test]
fn s_and_d_share_every_256_byte_microblock_and_permute_inside_it() {
    for eb in [8u32, 16] {
        for (s, d) in [(Swizzle::SW_4KB_S, Swizzle::SW_4KB_D), (Swizzle::SW_64KB_S, Swizzle::SW_64KB_D)] {
            let mut perm: Vec<Option<u64>> = vec![None; (256 / eb) as usize];
            for (w, h) in [(16, 16), (64, 64), (256, 128), (250, 150), (1024, 1024)] {
                let ls = Layout::new(&desc(w, h, eb, s)).unwrap();
                let ld = Layout::new(&desc(w, h, eb, d)).unwrap();
                assert_eq!(ls.size, ld.size, "{eb}B {w}x{h} size");
                for (mip, m) in ls.mips.iter().enumerate() {
                    for y in 0..m.height { for x in 0..m.width {
                        let os = ls.offset(mip as u32, x, y, 0).unwrap();
                        let od = ld.offset(mip as u32, x, y, 0).unwrap();
                        assert_eq!(os >> 8, od >> 8, "{eb}B {w}x{h} mip {mip} ({x},{y}): other microblock");
                        let (i, j) = (((os & 255) / u64::from(eb)) as usize, (od & 255) / u64::from(eb));
                        assert_eq!(*perm[i].get_or_insert(j), j, "{eb}B permutation not fixed");
                    }}
                }
            }
            eprintln!("{eb}B {s:?}->{d:?}: perm {:?}", perm);
        }
    }
}
