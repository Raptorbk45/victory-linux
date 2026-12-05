mod cases;
mod hole;
mod phase2;
mod s10bc;
mod s5p;
mod s10;
mod s5;
mod vk;

fn checks() -> bool {
    use cases::{CASES, check_equivalent, check_formula};
    use victory_formats::texture::Swizzle;
    let mut ok = true;
    for case in &CASES {
        for eb in [8u32, 16] {
            for sw in [Swizzle::SW_4KB_S, Swizzle::SW_64KB_D] {
                let bc = if eb == 8 {
                    ("BC1", check_equivalent(case, eb, sw, 71))
                } else {
                    ("BC7", check_equivalent(case, eb, sw, 98))
                };
                for (what, r) in [
                    ("formula", check_formula(case, eb, sw)),
                    bc,
                ] {
                    match r {
                        Ok(()) => println!("CHECK {what} {}B {sw:?} {}: OK", eb, case.id),
                        Err(e) => {
                            println!("CHECK {what} {}B {sw:?} {}: FAIL {e}", eb, case.id);
                            ok = false;
                        }
                    }
                }
            }
        }
    }
    ok
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_else(|| "all".into());
    if mode == "all" && !checks() {
        std::process::exit(1);
    }
    unsafe {
        let vk = match vk::Vk::new() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("ERROR {e}");
                std::process::exit(2);
            }
        };
        if std::env::var_os("INPLACE_SELFTEST_VVL").is_some() {
            vk.selftest_vvl();
        }
        if mode == "bc" {
            match vk::phase2_guard() {
                Ok(g) => println!("GUARD OK {g}"),
                Err(e) => {
                    println!("GUARD FAIL {e}");
                    std::process::exit(4);
                }
            }
            let ok = s10bc::run(&vk);
            std::process::exit(if ok { 0 } else { 1 });
        }
        if mode == "s5p" {
            match vk::phase2_guard() {
                Ok(g) => println!("GUARD OK {g}"),
                Err(e) => {
                    println!("GUARD FAIL {e}");
                    std::process::exit(4);
                }
            }
            let ok = s5p::run(&vk);
            std::process::exit(if ok { 0 } else { 1 });
        }
        if mode == "hole" {
            match vk::phase2_guard() {
                Ok(g) => println!("GUARD OK {g}"),
                Err(e) => {
                    println!("GUARD FAIL {e}");
                    std::process::exit(4);
                }
            }
            let ok = hole::run_prt(&vk);
            std::process::exit(if ok { 0 } else { 1 });
        }
        let (mut s10ok, mut s5ok) = (true, true);
        if mode == "all" || mode == "s10" {
            let (ok, tp) = s10::run(&vk);
            s10ok = ok && tp;
        }
        if mode == "all" || mode == "s5" {
            let (ok, tp) = s5::run(&vk);
            s5ok = ok && tp;
        }
        if mode == "phase2" {
            let ok = phase2::run(&vk);
            std::process::exit(if ok { 0 } else { 1 });
        }
        println!(
            "SUMMARY S10={} S5={}",
            if s10ok { "OK" } else { "FAIL" },
            if s5ok { "OK" } else { "FAIL" }
        );
        std::process::exit(if s10ok && s5ok { 0 } else { 1 });
    }
}
