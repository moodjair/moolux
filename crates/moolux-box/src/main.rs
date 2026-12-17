//! `box`: run programs from their own root filesystem, with resource limits.
//!
//! This isolates files, processes and (with `--net none`) the network, drops capabilities and
//! refuses a list of dangerous system calls (seccomp). It is still a thin boundary: containers
//! run as root with the host's user numbers (no user namespace), and share the kernel. Do not
//! run hostile code in it.

mod image;
mod json;
mod oci;
mod procs;
mod pull;
mod run;
mod seccomp;

const USAGE: &str = "usage:
  box import NAME FILE.tar[.gz] | -      create a container from a root filesystem
  box pull alpine [NAME]                 download the Alpine base (checked by SHA-256) and import it
  box pull IMAGE[:TAG] [NAME]            an image from Docker Hub or another registry (nginx, ghcr.io/o/n:1)
  box list | remove NAME
  box run [options] NAME [command [args...]]
      -d, --detach     run in the background; output goes to box logs NAME
  box ps | stop NAME | logs NAME         running containers
      --memory SIZE    for example 256M or 2G
      --cpus N         for example 0.5 or 2
      --pids N         maximum number of processes
      --env K=V        may be repeated
      --volume HOST:INSIDE   make a host directory visible
      --dir DIR        working directory inside
      --read-only      the root filesystem cannot be written (/tmp and /run stay writable)
      --tmpfs PATH     a writable memory directory; may be repeated
      --net none|host|private  no network but loopback; the host's (default); or one of its own (10.77.x.x/30 through a veth pair, NAT via the host)
      --no-seccomp     do not refuse dangerous system calls (for programs that need them)

examples:
  box pull alpine                                   (once; or box import NAME FILE.tar.gz)
  box run -d --memory 64M alpine /bin/sh -c 'while sleep 5; do date; done'
  box ps ; box logs alpine ; box stop alpine
  docker export CID | gzip | ssh moolux \"box import nginx -\"
  box run --memory 256M --cpus 0.5 alpine /bin/sh
  box run --volume /root/html:/usr/share/nginx/html nginx nginx -g 'daemon off;'
  box list | box remove nginx";

fn main() {
    // SAFETY: restoring the default disposition before any other thread exists.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or(&[]);
    let result = match args.first().map(String::as_str) {
        Some("import") => image::import(rest).map(|()| 0),
        None | Some("list") => image::list().map(|()| 0),
        Some("remove") => image::remove(rest).map(|()| 0),
        Some("pull" | "init") => pull::pull(rest).map(|()| 0),
        Some("ps") => procs::ps().map(|()| 0),
        Some("stop") => procs::stop(rest).map(|()| 0),
        Some("logs") => procs::logs(rest).map(|()| 0),
        Some("run") => run::run(rest),
        Some("help" | "-h" | "--help") => {
            println!("{}", USAGE);
            Ok(0)
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("box: {}", e);
            std::process::exit(125);
        }
    }
}
