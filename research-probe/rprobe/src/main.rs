//! Throwaway: what the crates say about a process on macOS, with no `unsafe` of our own.
#![forbid(unsafe_code)]

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::run();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use libproc::bsd_info::BSDInfo;
    use libproc::proc_pid::{self, PIDInfo, PidInfoFlavor, pidinfo};
    use libproc::processes::{ProcFilter, pids_by_path, pids_by_type, pids_by_type_and_path};
    use proc_pidinfo::{ProcFDInfo, ProcFDType, VnodeFdInfo, proc_pidfdinfo, proc_pidinfo_list};
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    /// `struct vnode_info_path` from <sys/proc_info.h>.
    #[repr(C)]
    struct VnodeInfoPath {
        stat: [u64; 17],
        kind: i32,
        pad: i32,
        fsid: [i32; 2],
        path: [u8; 1024],
    }

    /// `struct proc_vnodepathinfo`.
    #[repr(C)]
    struct VnodePathInfo {
        cdir: VnodeInfoPath,
        rdir: VnodeInfoPath,
    }

    impl PIDInfo for VnodePathInfo {
        fn flavor() -> PidInfoFlavor {
            PidInfoFlavor::VNodePathInfo
        }
    }

    /// `struct proc_regionwithpathinfo`: the region at an address, and the file it maps.
    #[repr(C)]
    struct RegionPathInfo {
        region: [u64; 12],
        file: VnodeInfoPath,
    }

    impl PIDInfo for RegionPathInfo {
        fn flavor() -> PidInfoFlavor {
            PidInfoFlavor::RegionPathInfo
        }
    }

    /// The running executable's inode and link count: `vst_nlink` and `vst_ino` of `vinfo_stat`.
    fn libproc_text(pid: i32) -> Result<(u64, u64), String> {
        let info = pidinfo::<RegionPathInfo>(pid, 0)?;
        Ok((info.file.stat[1], info.file.stat[0] >> 48))
    }

    fn libproc_cwd(pid: i32) -> Result<String, String> {
        let info = pidinfo::<VnodePathInfo>(pid, 0)?;
        let bytes: Vec<u8> = (info.cdir.path.iter().copied()).take_while(|b| *b != 0).collect();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Every pid with a descriptor on the terminal `rdev`, through the `proc_pidinfo` crate.
    fn holders(rdev: u32) -> Vec<u32> {
        let mut found = pids_by_type(ProcFilter::All).unwrap_or_default();
        found.retain(|pid| {
            let pid = proc_pidinfo::Pid(*pid);
            let fds = proc_pidinfo_list::<ProcFDInfo>(pid).unwrap_or_default();
            fds.iter().any(|fd| {
                fd.fd_type() == Ok(ProcFDType::VNODE)
                    && proc_pidfdinfo::<VnodeFdInfo>(pid, fd.proc_fd)
                        .ok()
                        .flatten()
                        .is_some_and(|v| v.pvi.vi_stat.vst_rdev == rdev)
            })
        });
        found
    }

    /// Every pid in the session `sid`, whether or not its leader still runs.
    fn members(sid: i32) -> Vec<u32> {
        let mut found = pids_by_type(ProcFilter::All).unwrap_or_default();
        found.retain(|pid| {
            let raw = nix::unistd::Pid::from_raw(*pid as i32);
            nix::unistd::getsid(Some(raw)).is_ok_and(|s| s.as_raw() == sid)
        });
        found
    }

    fn kind() -> ProcessRefreshKind {
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .with_exe(UpdateKind::Always)
    }

    fn new_system() -> System {
        System::new().expect("sysinfo's System")
    }

    fn refresh(system: &mut System, pid: i32) {
        let pid = Pid::from_u32(pid as u32);
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind());
    }

    fn print_sysinfo(system: &System, pid: i32) {
        match system.process(Pid::from_u32(pid as u32)) {
            None => println!("    sysinfo                      no such process"),
            Some(p) => {
                // The name of a variable only, never its value: `cmd` can hold the environment.
                let cmd: Vec<String> = (p.cmd().iter())
                    .map(|a| a.to_string_lossy().split('=').next().unwrap_or("").to_owned())
                    .collect();
                println!(
                    "    sysinfo                      name={:?} exe={:?} cwd={:?} status={:?} session={:?} cmd(before any =)={cmd:?}",
                    p.name(), p.exe(), p.cwd(), p.status(), p.session_id()
                );
            }
        }
    }

    fn facts(pid: i32) {
        let mut system = new_system();
        refresh(&mut system, pid);
        print_sysinfo(&system, pid);
        println!("    libproc::name                {:?}", proc_pid::name(pid));
        println!("    libproc::pidpath             {:?}", proc_pid::pidpath(pid));
        println!("    libproc::kproc_info          {:?}", proc_pid::kproc_info(pid).map(|k| (k.status, k.comm)));
        println!("    libproc::pidinfo BSDInfo,0   {:?}", pidinfo::<BSDInfo>(pid, 0).map(|b| b.pbi_status));
        println!("    libproc::pidinfo BSDInfo,1   {:?}", pidinfo::<BSDInfo>(pid, 1).map(|b| b.pbi_status));
        println!("    libproc + own struct, cwd    {:?}", libproc_cwd(pid));
        let raw = nix::unistd::Pid::from_raw(pid);
        println!("    nix getsid                   {:?}", nix::unistd::getsid(Some(raw)));
        println!("    nix kill(pid, 0)             {:?}", nix::sys::signal::kill(raw, None));
    }

    fn time(label: &str, n: usize, mut call: impl FnMut()) {
        let mut taken: Vec<Duration> = (0..n)
            .map(|_| {
                let start = Instant::now();
                call();
                start.elapsed()
            })
            .collect();
        taken.sort();
        println!("    {label:<44} median {:>9.2?}   p99 {:>9.2?}   (n={n})", taken[n / 2], taken[n * 99 / 100]);
    }

    pub fn run() {
        let args: Vec<String> = std::env::args().collect();
        let pid: i32 = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(0);
        match args.get(1).map(String::as_str) {
            Some("facts") => facts(pid),
            // One System kept over an `exec` in the same pid.
            Some("stale") => {
                let mut system = new_system();
                refresh(&mut system, pid);
                print_sysinfo(&system, pid);
                std::thread::sleep(Duration::from_secs(3));
                refresh(&mut system, pid);
                print_sysinfo(&system, pid);
            }
            Some("bypath") => {
                let found = pids_by_type_and_path(ProcFilter::ByProgramGroup { pgrpid: pid as u32 }, Path::new(&args[3]), false, false);
                println!("    libproc::pids_by_type_and_path(group {pid}) = {found:?}");
                println!("    libproc + own struct, text   (inode, links) = {:?}", libproc_text(pid));
            }
            // What `std::env::current_exe` says before and after the file is replaced.
            Some("self") => {
                println!("    current_exe {:?}", std::env::current_exe());
                println!("    canonicalize {:?}", std::env::current_exe().and_then(std::fs::canonicalize));
                std::thread::sleep(Duration::from_secs(3));
                println!("    3 s later: current_exe {:?}", std::env::current_exe());
            }
            Some("tty") => {
                use std::os::unix::fs::MetadataExt;
                let path = Path::new(&args[2]);
                let rdev = std::fs::metadata(path).expect("the terminal").rdev() as u32;
                println!("    proc_pidinfo crate, holders  {:?}", holders(rdev));
                println!("    libproc::pids_by_path        {:?}", pids_by_path(path, false, false));
                time("holders, proc_pidinfo crate", 20, || drop(holders(rdev)));
            }
            Some("members") => println!("    pids whose getsid is {pid}: {:?}", members(pid)),
            Some("host") => println!("    nix gethostname {:?}", nix::unistd::gethostname()),
            Some("cost") => {
                time("sysinfo: new System, one pid", 200, || refresh(&mut new_system(), pid));
                let mut kept = new_system();
                time("sysinfo: kept System, one pid", 500, || refresh(&mut kept, pid));
                time("libproc::name", 2000, || drop(proc_pid::name(pid)));
                time("libproc::pidpath", 2000, || drop(proc_pid::pidpath(pid)));
                time("libproc + own struct, cwd", 2000, || drop(libproc_cwd(pid)));
                time("nix getsid", 2000, || drop(nix::unistd::getsid(Some(nix::unistd::Pid::from_raw(pid)))));
            }
            _ => std::thread::sleep(Duration::from_secs(30)),
        }
    }
}
