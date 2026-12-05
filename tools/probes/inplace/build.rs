fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    for s in ["s10_fetch", "s5_detile", "bc_decode", "s5_perm"] {
        println!("cargo:rerun-if-changed=shaders/{s}.comp");
        let ok = std::process::Command::new("glslangValidator")
            .args(["-V", "--target-env", "vulkan1.3", "-o", &format!("{out}/{s}.spv"), &format!("shaders/{s}.comp")])
            .status().expect("glslangValidator").success();
        assert!(ok, "glslangValidator failed on {s}");
    }
}
