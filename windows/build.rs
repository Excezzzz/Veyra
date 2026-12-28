fn main() {
    println!("cargo:rerun-if-env-changed=VEYRA_LINUX_WORKER");
    let dest = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("worker");
    if let Some(path) = std::env::var_os("VEYRA_LINUX_WORKER") {
        let path = std::path::Path::new(&path);
        println!("cargo:rerun-if-changed={}", path.display());
        use sha2::{Digest, Sha256};
        let worker = std::fs::read(path).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(&worker)),
            include_str!("worker.sha256").trim(),
            "Unexpected worker"
        );
        std::fs::write(dest, worker).unwrap();
    } else {
        std::fs::write(dest, []).unwrap();
    }
}
