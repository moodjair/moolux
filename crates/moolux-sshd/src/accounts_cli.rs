//! `adduser` and `deluser`.

use moolux_users::{add, groups, remove, set_admin};

pub fn run_adduser(args: &[String]) -> i32 {
    let (flags, names): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| *a == "--admin");
    let [name] = names[..] else {
        eprintln!("usage: adduser [--admin] NAME   (then set its password with: passwd NAME)");
        return 1;
    };
    match add(name).and_then(|u| set_admin(&u.name, !flags.is_empty()).map(|()| u)) {
        Ok(u) => {
            println!("adduser: {} created (uid {}, home {}); set a password with: passwd {}", u.name, u.uid, u.home, u.name);
            0
        }
        Err(e) => {
            eprintln!("adduser: {}", e);
            1
        }
    }
}

pub fn run_deluser(args: &[String]) -> i32 {
    let (purge, names): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| *a == "--remove-home");
    let [name] = names[..] else {
        eprintln!("usage: deluser [--remove-home] NAME");
        return 1;
    };
    match remove(name, !purge.is_empty()) {
        Ok(()) => {
            println!("deluser: {} removed", name);
            0
        }
        Err(e) => {
            eprintln!("deluser: {}", e);
            1
        }
    }
}

/// `useradd [-m] [-s SHELL] [-G GROUP,...] NAME` as other systems spell `adduser`.
pub fn run_useradd(args: &[String]) -> i32 {
    let (mut extra, mut name) = (Vec::new(), None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            // There is always a home directory and one shell.
            "-m" | "--create-home" => {}
            "-s" | "--shell" => {
                it.next();
            }
            "-G" | "--groups" => extra.extend(it.next().into_iter().flat_map(|l| l.split(',')).map(String::from)),
            s if s.starts_with('-') || name.is_some() => {
                eprintln!("usage: useradd [-m] [-G GROUP,...] NAME   (see also: adduser)");
                return 1;
            }
            _ => name = Some(a),
        }
    }
    let Some(name) = name else {
        eprintln!("usage: useradd [-m] [-G GROUP,...] NAME");
        return 1;
    };
    let made = add(name);
    let mut code = done("useradd", made.map(|u| format!("{} created (uid {}); set a password with: passwd {}", u.name, u.uid, u.name)));
    if code == 0 {
        for group in extra.iter().filter(|g| !g.is_empty()) {
            code |= done("useradd", groups::set_member(group, name, true).map(|()| format!("{} added to {}", name, group)));
        }
    }
    code
}

/// `userdel [-r] NAME`.
pub fn run_userdel(args: &[String]) -> i32 {
    let purge = args.iter().any(|a| a == "-r" || a == "--remove");
    let names: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    let [name] = names[..] else {
        eprintln!("usage: userdel [-r] NAME");
        return 1;
    };
    done("userdel", remove(name, purge).map(|()| format!("{} removed", name)))
}

/// `chpasswd`: `NAME:PASSWORD` lines on standard input.
pub fn run_chpasswd(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("usage: chpasswd < lines of NAME:PASSWORD");
        return 1;
    }
    // SAFETY: plain getter.
    if unsafe { libc::getuid() } != 0 {
        eprintln!("chpasswd: only root can set passwords");
        return 1;
    }
    let mut code = 0;
    for line in std::io::stdin().lines() {
        let Ok(line) = line else { return 1 };
        if line.is_empty() {
            continue;
        }
        let result = match line.split_once(':') {
            Some((name, password)) if moolux_users::all().iter().any(|u| u.name == name) => {
                moolux_users::set_password(name, password).map_err(|e| format!("{}: {}", name, e))
            }
            Some((name, _)) => Err(format!("no such user: {}", name)),
            // The line may hold a password: it is not repeated.
            None => Err("a line is not NAME:PASSWORD".into()),
        };
        if let Err(e) = result {
            eprintln!("chpasswd: {}", e);
            code = 1;
        }
    }
    code
}

// --- groups ------------------------------------------------------------------------------

fn done(program: &str, result: Result<String, String>) -> i32 {
    match result {
        Ok(message) => {
            println!("{}: {}", program, message);
            0
        }
        Err(e) => {
            eprintln!("{}: {}", program, e);
            1
        }
    }
}

pub fn run_groupadd(args: &[String]) -> i32 {
    let (gid, name) = match args {
        [flag, gid, name] if flag == "-g" => (gid.parse::<u32>().ok(), name),
        [name] if !name.starts_with('-') => (None, name),
        _ => {
            eprintln!("usage: groupadd [-g GID] NAME");
            return 1;
        }
    };
    if args.len() == 3 && gid.is_none() {
        eprintln!("groupadd: '{}' is not a group number", args[1]);
        return 1;
    }
    done("groupadd", groups::add(name, gid).map(|g| format!("group {} created (gid {})", g.name, g.gid)))
}

pub fn run_groupdel(args: &[String]) -> i32 {
    let [name] = args else {
        eprintln!("usage: groupdel NAME");
        return 1;
    };
    done("groupdel", groups::remove(name).map(|()| format!("group {} removed", name)))
}

/// `gpasswd -a USER GROUP` and `gpasswd -d USER GROUP`.
pub fn run_gpasswd(args: &[String]) -> i32 {
    let [flag, user, group] = args else {
        eprintln!("usage: gpasswd -a USER GROUP   |   gpasswd -d USER GROUP");
        return 1;
    };
    let add = match flag.as_str() {
        "-a" => true,
        "-d" => false,
        _ => {
            eprintln!("usage: gpasswd -a USER GROUP   |   gpasswd -d USER GROUP");
            return 1;
        }
    };
    done("gpasswd", groups::set_member(group, user, add).map(|()| format!("{} {} {} (applies at its next login)", user, if add { "added to" } else { "removed from" }, group)))
}

/// `usermod -aG GROUP[,GROUP...] USER`: the only form there is.
pub fn run_usermod(args: &[String]) -> i32 {
    let [flag, list, user] = args else {
        eprintln!("usage: usermod -aG GROUP[,GROUP...] USER");
        return 1;
    };
    if flag != "-aG" && flag != "-Ga" {
        eprintln!("usage: usermod -aG GROUP[,GROUP...] USER   (nothing else can be changed)");
        return 1;
    }
    let mut code = 0;
    for group in list.split(',').filter(|g| !g.is_empty()) {
        code |= done("usermod", groups::set_member(group, user, true).map(|()| format!("{} added to {}", user, group)));
    }
    code
}
