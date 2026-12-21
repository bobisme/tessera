use std::{
    collections::BTreeSet,
    env, fs,
    io::ErrorKind,
    net::TcpStream,
    process::{self, Command},
    time::Duration,
};

fn entries(path: &str) -> BTreeSet<String> {
    fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn main() {
    let mut args = env::args().skip(1);
    match args.next().unwrap().as_str() {
        "layout" => {
            assert_eq!(
                entries("/"),
                ["app", "lib64", "runtime"].map(str::to_owned).into()
            );
            assert_eq!(entries("/lib64"), ["ld-linux-x86-64.so.2".into()].into());
            assert_eq!(entries("/runtime"), args.collect());
            assert_eq!(env::var("LD_LIBRARY_PATH").unwrap(), "/runtime");
            assert!(env::var_os("PATH").is_none());
            assert_eq!(
                fs::write("/sentinel", b"undeclared").unwrap_err().kind(),
                ErrorKind::ReadOnlyFilesystem
            );
        }
        "interpreter" => {
            let tessera = args.next().unwrap();
            let source = args.next().unwrap();
            match Command::new(tessera).arg("run").arg(source).status() {
                Ok(status) => assert!(status.success(), "{status}"),
                Err(error) if error.kind() == ErrorKind::NotFound => process::exit(41),
                Err(error) => panic!("{error}"),
            }
        }
        "service" => {
            let endpoint = args.next().unwrap().parse().unwrap();
            match TcpStream::connect_timeout(&endpoint, Duration::from_secs(1)) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::ConnectionRefused => process::exit(42),
                Err(error) => panic!("{error}"),
            }
        }
        mode => panic!("unexpected mode {mode}"),
    }
}
