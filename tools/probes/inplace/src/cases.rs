use victory_formats::texture::{
    Desc, Dimension, Layout, Swizzle, Texture, TextureDesc,
};

#[derive(Clone, Copy)]
pub struct Case {
    pub id: &'static str,
    pub w: u32,
    pub h: u32,
    pub ew: u32,
    pub eh: u32,
    pub mips: u32,
}

pub const CASES: [Case; 5] = [
    Case { id: "c64", w: 64, h: 64, ew: 16, eh: 16, mips: 5 },
    Case { id: "c256", w: 256, h: 256, ew: 64, eh: 64, mips: 7 },
    Case { id: "c1024x512", w: 1024, h: 512, ew: 256, eh: 128, mips: 9 },
    Case { id: "c1000x600", w: 1000, h: 600, ew: 250, eh: 150, mips: 8 },
    Case { id: "c4096", w: 4096, h: 4096, ew: 1024, eh: 1024, mips: 11 },
];

pub fn eq_desc(case: &Case, eb: u32, swizzle: Swizzle) -> Desc {
    Desc {
        dimension: Dimension::Tex2d,
        width: case.ew,
        height: case.eh,
        depth: 1,
        mips: case.mips,
        element_bytes: eb,
        block: 1,
        samples: 1,
        swizzle,
    }
}

pub fn masks(eb: u32, swizzle: Swizzle) -> ([u32; 16], [u32; 16]) {
    let side = if eb == 8 { 4096 } else { 2048 };
    let d = Desc {
        dimension: Dimension::Tex2d,
        width: side,
        height: side,
        depth: 1,
        mips: 1,
        element_bytes: eb,
        block: 1,
        samples: 1,
        swizzle,
    };
    let l = Layout::new(&d).unwrap();
    let o0 = l.offset(0, 0, 0, 0).unwrap();
    let mut xm = [0u32; 16];
    let mut ym = [0u32; 16];
    let bx = l.block[0].trailing_zeros();
    let by = l.block[1].trailing_zeros();
    for b in 0..bx {
        xm[b as usize] = (l.offset(0, 1 << b, 0, 0).unwrap() - o0) as u32;
    }
    for b in 0..by {
        ym[b as usize] = (l.offset(0, 0, 1 << b, 0).unwrap() - o0) as u32;
    }
    (xm, ym)
}

pub fn formula(
    l: &Layout,
    mip: u32,
    x: u32,
    y: u32,
    xm: &[u32; 16],
    ym: &[u32; 16],
) -> u64 {
    let m = &l.mips[mip as usize];
    let bl = l.alignment.trailing_zeros();
    let bw = l.block[0].trailing_zeros();
    let bh = l.block[1].trailing_zeros();
    let (tx, ty) = m.tail.map_or((0, 0), |t| (t.x, t.y));
    let xx = x + tx;
    let yy = y + ty;
    let fx = |v: u32| {
        let mut r = 0u32;
        for b in 0..bw {
            if (v >> b) & 1 != 0 {
                r ^= xm[b as usize];
            }
        }
        r as u64
    };
    let fy = |v: u32| {
        let mut r = 0u32;
        for b in 0..bh {
            if (v >> b) & 1 != 0 {
                r ^= ym[b as usize];
            }
        }
        r as u64
    };
    let bw_mask = (1u32 << bw) - 1;
    let bh_mask = (1u32 << bh) - 1;
    m.offset
        + (u64::from((yy >> bh) * (m.pitch >> bw) + (xx >> bw)) << bl)
        + (fx(xx & bw_mask) ^ fy(yy & bh_mask))
}

pub fn word(mip: u32, x: u32, y: u32) -> [u32; 4] {
    let w0 = (mip << 28) | (y << 14) | x;
    let w1 = w0 ^ 0x9E37_79B9;
    let w2 = !w0;
    let w3 = w0.rotate_left(13) ^ 0x5A5A_5A5A;
    [w0, w1, w2, w3]
}

pub fn fill(case: &Case, eb: u32, l: &Layout) -> (Vec<Vec<u8>>, Vec<u8>) {
    let mut linear = Vec::new();
    for mip in 0..case.mips {
        let m = &l.mips[mip as usize];
        let mut bytes = vec![0u8; (m.width * m.height * eb) as usize];
        for y in 0..m.height {
            for x in 0..m.width {
                let w = word(mip, x, y);
                let at = ((y * m.width + x) * eb) as usize;
                for k in 0..(eb / 4) as usize {
                    bytes[at + k * 4..at + k * 4 + 4].copy_from_slice(&w[k].to_le_bytes());
                }
            }
        }
        linear.push(bytes);
    }
    let mut tiled = vec![0xCDu8; l.size as usize];
    for mip in 0..case.mips {
        let m = &l.mips[mip as usize];
        l.tile(&mut tiled, mip, 0, &linear[mip as usize], (m.width * eb) as usize, 0)
            .unwrap();
    }
    (linear, tiled)
}

pub fn check_formula(case: &Case, eb: u32, swizzle: Swizzle) -> Result<(), String> {
    let l = Layout::new(&eq_desc(case, eb, swizzle)).map_err(|e| format!("{e:?}"))?;
    let (xm, ym) = masks(eb, swizzle);
    for mip in 0..case.mips {
        let m = &l.mips[mip as usize];
        for y in 0..m.height {
            for x in 0..m.width {
                let want = l.offset(mip, x, y, 0).map_err(|e| format!("{e:?}"))?;
                let got = formula(&l, mip, x, y, &xm, &ym);
                if want != got {
                    return Err(format!(
                        "mip={mip} x={x} y={y} offset={want:#x} formula={got:#x}"
                    ));
                }
            }
        }
    }
    Ok(())
}

pub fn check_equivalent(case: &Case, eb: u32, swizzle: Swizzle, format: u32) -> Result<(), String> {
    let eq = Layout::new(&eq_desc(case, eb, swizzle)).map_err(|e| format!("{e:?}"))?;
    let tex = Texture::new(&TextureDesc {
        dimension: Dimension::Tex2d,
        width: case.w,
        height: case.h,
        depth_or_array: 1,
        mips: 0,
        format,
        samples: 1,
        swizzle,
    })
    .map_err(|e| format!("{e:?}"))?;
    let bc = &tex.planes[0].layout;
    for mip in 0..case.mips.min(bc.mips.len() as u32) {
        let b = &bc.mips[mip as usize];
        let e = &eq.mips[mip as usize];
        for y in 0..e.height.min(b.height) {
            for x in 0..e.width.min(b.width) {
                let bo = bc.offset(mip, x, y, 0).map_err(|e| format!("{e:?}"))?;
                let eo = eq.offset(mip, x, y, 0).map_err(|e| format!("{e:?}"))?;
                if bo != eo {
                    return Err(format!(
                        "mip={mip} x={x} y={y} bc={bo:#x} eq={eo:#x}"
                    ));
                }
            }
        }
    }
    Ok(())
}
