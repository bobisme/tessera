use std::{env, path::PathBuf, process::Command};
fn main() {
    assert_eq!(env::var("TARGET").unwrap(), "x86_64-unknown-linux-gnu");
    println!("cargo:rerun-if-changed=driver.c");
    for name in ["driver", "text"] {
        let mut cmd = Command::new("gcc");
        cmd.args(["-Wall", "-Werror", "-O2", "-c", "driver.c"]);
        if name == "text" {
            cmd.arg("-DTEXT");
        }
        assert!(
            cmd.arg("-o")
                .arg(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(format!("{name}.o")))
                .status()
                .unwrap()
                .success()
        );
    }
}
