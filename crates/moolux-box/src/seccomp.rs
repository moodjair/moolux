//! A baseline seccomp filter for containers: the calls that load code into the kernel,
//! reboot or change the machine's clock, mount, make new namespaces, or reach kernel
//! interfaces with a long history of holes are refused with EPERM; all others pass. The
//! capabilities a container keeps (see run.rs) already forbid most of these, so this is a
//! second lock, not the first. Only x86_64: another ABI of the process is killed.

use std::io;

const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const RET_ALLOW: u32 = 0x7fff_0000;
const RET_KILL_PROCESS: u32 = 0x8000_0000;
const RET_ERRNO: u32 = 0x0005_0000;

// Classic BPF opcodes.
const LD_W_ABS: u16 = 0x20;
const JEQ_K: u16 = 0x15;
const JSET_K: u16 = 0x45;
const RET_K: u16 = 0x06;

/// Offsets into `struct seccomp_data`.
const OFFSET_NR: u32 = 0;
const OFFSET_ARCH: u32 = 4;
const OFFSET_ARG0: u32 = 16;
const X32_BIT: u32 = 0x4000_0000;

/// Refused outright.
const DENIED: &[i64] = &[
    libc::SYS_kexec_load,
    libc::SYS_kexec_file_load,
    libc::SYS_init_module,
    libc::SYS_finit_module,
    libc::SYS_delete_module,
    libc::SYS_reboot,
    libc::SYS_swapon,
    libc::SYS_swapoff,
    libc::SYS_acct,
    libc::SYS_settimeofday,
    libc::SYS_clock_settime,
    libc::SYS_clock_adjtime,
    libc::SYS_adjtimex,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_open_by_handle_at,
    libc::SYS_name_to_handle_at,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_userfaultfd,
    libc::SYS_iopl,
    libc::SYS_ioperm,
    libc::SYS_quotactl,
    libc::SYS_lookup_dcookie,
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_move_pages,
    libc::SYS_mbind,
    libc::SYS_set_mempolicy,
];

/// `clone` flags that make a new namespace (of the mount, UTS, IPC, user, PID and network
/// kinds, and cgroups).
const NAMESPACE_FLAGS: u32 = 0x0002_0000 | 0x0400_0000 | 0x0800_0000 | 0x1000_0000 | 0x2000_0000 | 0x4000_0000 | 0x0200_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

fn insn(code: u16, jt: u8, jf: u8, k: u32) -> Insn {
    Insn { code, jt, jf, k }
}

/// The filter program.
pub fn program() -> Vec<Insn> {
    let n = DENIED.len();
    // Layout: 0 arch, 1 check, 2 nr, 3 x32 check, 4..4+n denied, then clone, clone3, allow,
    // load arg, test flags, allow again (jumps only go forward), deny, no-sys, kill.
    let first = 4;
    let clone = first + n;
    let clone3 = clone + 1;
    let allow = clone3 + 1;
    let arg = allow + 1;
    let test = arg + 1;
    let allow_clone = test + 1;
    let deny = allow_clone + 1;
    let nosys = deny + 1;
    let kill = nosys + 1;
    // The offset a jump at `from` needs to land on `to`.
    let to = |from: usize, target: usize| (target - from - 1) as u8;

    let mut p = vec![
        insn(LD_W_ABS, 0, 0, OFFSET_ARCH),
        insn(JEQ_K, 0, to(1, kill), AUDIT_ARCH_X86_64),
        insn(LD_W_ABS, 0, 0, OFFSET_NR),
        // The x32 ABI numbers its calls from 0x40000000: the list above would not know them.
        insn(JSET_K, to(3, kill), 0, X32_BIT),
    ];
    for (i, &nr) in DENIED.iter().enumerate() {
        p.push(insn(JEQ_K, to(first + i, deny), 0, nr as u32));
    }
    p.push(insn(JEQ_K, to(clone, arg), 0, libc::SYS_clone as u32));
    // clone3 takes its flags through memory a filter cannot read: ENOSYS makes libraries
    // use clone, which can be checked.
    p.push(insn(JEQ_K, to(clone3, nosys), 0, libc::SYS_clone3 as u32));
    p.push(insn(RET_K, 0, 0, RET_ALLOW));
    p.push(insn(LD_W_ABS, 0, 0, OFFSET_ARG0));
    p.push(insn(JSET_K, to(test, deny), to(test, allow_clone), NAMESPACE_FLAGS));
    p.push(insn(RET_K, 0, 0, RET_ALLOW));
    p.push(insn(RET_K, 0, 0, RET_ERRNO | libc::EPERM as u32));
    p.push(insn(RET_K, 0, 0, RET_ERRNO | libc::ENOSYS as u32));
    p.push(insn(RET_K, 0, 0, RET_KILL_PROCESS));
    debug_assert_eq!(p.len(), kill + 1);
    p
}

/// Load the filter into this process (and what it starts). Needs no_new_privs.
pub fn install() -> Result<(), String> {
    let mut filter: Vec<libc::sock_filter> = program()
        .iter()
        .map(|i| libc::sock_filter { code: i.code, jt: i.jt, jf: i.jf, k: i.k })
        .collect();
    let prog = libc::sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
    // SAFETY: `prog` points at `filter`, which outlives the call; the kernel copies it.
    let r = unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &prog as *const libc::sock_fprog) };
    if r != 0 {
        return Err(format!("seccomp: {}", io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the filter answers for a call: the kernel's own rules for these few opcodes.
    fn verdict(arch: u32, nr: i64, arg0: u32) -> u32 {
        let program = program();
        let load = |offset: u32| match offset {
            OFFSET_NR => nr as u32,
            OFFSET_ARCH => arch,
            OFFSET_ARG0 => arg0,
            _ => panic!("unexpected offset {}", offset),
        };
        let (mut pc, mut acc) = (0usize, 0u32);
        loop {
            let i = program[pc];
            pc += 1;
            match i.code {
                LD_W_ABS => acc = load(i.k),
                JEQ_K => pc += usize::from(if acc == i.k { i.jt } else { i.jf }),
                JSET_K => pc += usize::from(if acc & i.k != 0 { i.jt } else { i.jf }),
                RET_K => return i.k,
                other => panic!("opcode {:#x}", other),
            }
        }
    }

    fn call(nr: i64) -> u32 {
        verdict(AUDIT_ARCH_X86_64, nr, 0)
    }

    #[test]
    fn ordinary_calls_pass() {
        for nr in [libc::SYS_read, libc::SYS_write, libc::SYS_openat, libc::SYS_execve, libc::SYS_socket, libc::SYS_connect, libc::SYS_futex, libc::SYS_ptrace, libc::SYS_chroot, libc::SYS_setuid, libc::SYS_sethostname] {
            assert_eq!(call(nr), RET_ALLOW, "syscall {}", nr);
        }
    }

    #[test]
    fn dangerous_calls_are_refused_with_eperm() {
        for &nr in DENIED {
            assert_eq!(call(nr), RET_ERRNO | libc::EPERM as u32, "syscall {}", nr);
        }
        assert_eq!(call(libc::SYS_kexec_load), RET_ERRNO | 1);
        assert_eq!(call(libc::SYS_bpf), RET_ERRNO | 1);
    }

    #[test]
    fn clone_is_checked_for_new_namespaces() {
        let plain = 0x0000_0011; // SIGCHLD | CLONE_VM-like bits of a fork or thread
        assert_eq!(verdict(AUDIT_ARCH_X86_64, libc::SYS_clone, plain), RET_ALLOW);
        assert_eq!(verdict(AUDIT_ARCH_X86_64, libc::SYS_clone, 0x0000_0100 | 0x0001_0000), RET_ALLOW, "a thread");
        for flag in [0x1000_0000u32, 0x4000_0000, 0x0002_0000, 0x2000_0000, 0x0400_0000, 0x0800_0000, 0x0200_0000] {
            assert_eq!(verdict(AUDIT_ARCH_X86_64, libc::SYS_clone, plain | flag), RET_ERRNO | libc::EPERM as u32, "flag {:#x}", flag);
        }
    }

    #[test]
    fn clone3_falls_back_to_clone() {
        assert_eq!(call(libc::SYS_clone3), RET_ERRNO | libc::ENOSYS as u32);
    }

    #[test]
    fn another_abi_is_killed() {
        assert_eq!(verdict(0x4000_0003, libc::SYS_read, 0), RET_KILL_PROCESS);
        // x32 shares the arch but sets bit 30 of the number: its kexec_load must not pass.
        assert_eq!(verdict(AUDIT_ARCH_X86_64, 0x4000_0000 | libc::SYS_kexec_load, 0), RET_KILL_PROCESS);
        assert_eq!(verdict(AUDIT_ARCH_X86_64, 0x4000_0000 | libc::SYS_read, 0), RET_KILL_PROCESS);
    }

    #[test]
    fn jumps_stay_inside_the_program() {
        let p = program();
        assert!(p.len() < 4096);
        for (i, ins) in p.iter().enumerate() {
            if ins.code == JEQ_K || ins.code == JSET_K {
                assert!(i + 1 + usize::from(ins.jt) < p.len() && i + 1 + usize::from(ins.jf) < p.len(), "at {}", i);
            }
        }
    }
}
