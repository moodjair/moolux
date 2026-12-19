//! Groups: `/etc/group` lists them, each with its members. A person who is a member gets
//! the group's rights in files and devices from the next login on (see `supplementary`).
//! The edits are made on the text, so that they can be tested without touching a system.

use std::path::Path;

use super::{lookup, read_or_empty, replace, valid_name, Files, User};

pub(crate) const GROUP: &str = "/etc/group";
/// Groups of the system itself: not made, not removed here.
const PROTECTED: [u32; 3] = [0, 29, 65534];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub gid: u32,
    pub members: Vec<String>,
}

/// The groups in a group-style text; a line that is not one is skipped.
pub fn parse(text: &str) -> Vec<Group> {
    text.lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split(':').collect();
            if c.len() < 3 || c[0].is_empty() {
                return None;
            }
            Some(Group {
                name: c[0].to_string(),
                gid: c[2].parse().ok()?,
                members: c.get(3).map(|m| m.split(',').filter(|s| !s.is_empty()).map(String::from).collect()).unwrap_or_default(),
            })
        })
        .collect()
}

pub fn render(groups: &[Group]) -> String {
    groups.iter().map(|g| format!("{}:x:{}:{}\n", g.name, g.gid, g.members.join(","))).collect()
}

/// The groups `user` is a member of, `primary` first.
pub fn of(user: &str, primary: u32, groups: &[Group]) -> Vec<u32> {
    let mut list = vec![primary];
    for g in groups {
        if g.members.iter().any(|m| m == user) && !list.contains(&g.gid) {
            list.push(g.gid);
        }
    }
    list
}

/// What a login of `user` gives its processes (the list for `setgroups`). When the file
/// cannot be read, the primary group alone.
pub fn supplementary(user: &User) -> Vec<u32> {
    let text = std::fs::read_to_string(GROUP).unwrap_or_default();
    of(&user.name, user.gid, &parse(&text))
}

/// The same for an account known by its numbers (what a program that has only those has).
pub fn for_uid(uid: u32, gid: u32) -> Vec<u32> {
    match super::all().into_iter().find(|u| u.uid == uid) {
        Some(u) => supplementary(&u),
        None => vec![gid],
    }
}

fn next_gid(groups: &[Group], taken: &[u32]) -> Result<u32, String> {
    let highest = groups.iter().map(|g| g.gid).chain(taken.iter().copied()).filter(|g| (1000..65000).contains(g)).max();
    match highest.map_or(1000, |m| m + 1) {
        gid if gid < 65000 => Ok(gid),
        _ => Err("no group ids left".into()),
    }
}

/// `text` with an account's own group (named as the account, gid = its gid), unless a
/// group of that name or number is there already.
pub fn with_own(text: &str, name: &str, gid: u32) -> String {
    let mut groups = parse(text);
    if PROTECTED.contains(&gid) || groups.iter().any(|g| g.name == name || g.gid == gid) {
        return text.to_string();
    }
    groups.push(Group { name: name.into(), gid, members: Vec::new() });
    render(&groups)
}

/// `text` without a removed account's own group (only that name with that number).
pub fn without_own(text: &str, name: &str, gid: u32) -> String {
    let mut groups = parse(text);
    let before = groups.len();
    groups.retain(|g| !(g.name == name && g.gid == gid && !PROTECTED.contains(&gid)));
    if groups.len() == before {
        return text.to_string();
    }
    render(&groups)
}

/// Accounts made before their own group was written get it now (done by `desk --boot`, as root).
pub fn complete() -> Result<(), String> {
    let files = Files::system();
    let _lock = files.lock()?;
    let text = read_or_empty(group_path())?;
    let mut out = text.clone();
    for u in super::all().iter().filter(|u| u.uid >= 1000) {
        out = with_own(&out, &u.name, u.gid);
    }
    if out != text {
        save(&out)?;
    }
    Ok(())
}

/// `text` with a new group; `taken` are the group numbers the accounts use already.
pub fn add_to(text: &str, name: &str, gid: Option<u32>, taken: &[u32]) -> Result<(String, Group), String> {
    if !valid_name(name) {
        return Err(format!("'{}' is not a valid group name (lowercase letters, digits, - and _)", name));
    }
    let mut groups = parse(text);
    if groups.iter().any(|g| g.name == name) {
        return Err(format!("group '{}' exists already", name));
    }
    let gid = match gid {
        Some(g) if PROTECTED.contains(&g) || g < 100 => return Err(format!("group number {} belongs to the system", g)),
        Some(g) if groups.iter().any(|x| x.gid == g) => return Err(format!("group number {} is used already", g)),
        Some(g) => g,
        None => next_gid(&groups, taken)?,
    };
    let group = Group { name: name.into(), gid, members: Vec::new() };
    groups.push(group.clone());
    Ok((render(&groups), group))
}

/// `text` without the group; `primary` are the group numbers accounts have as their main one.
pub fn remove_from(text: &str, name: &str, primary: &[u32]) -> Result<String, String> {
    let mut groups = parse(text);
    let Some(at) = groups.iter().position(|g| g.name == name) else {
        return Err(format!("no group '{}'", name));
    };
    let gid = groups[at].gid;
    if PROTECTED.contains(&gid) || gid < 100 {
        return Err(format!("'{}' is a group of the system", name));
    }
    if primary.contains(&gid) {
        return Err(format!("'{}' is the main group of an account", name));
    }
    groups.remove(at);
    Ok(render(&groups))
}

/// `text` with `user` added to (or taken from) `group`.
pub fn member_in(text: &str, group: &str, user: &str, add: bool) -> Result<String, String> {
    let mut groups = parse(text);
    let Some(g) = groups.iter_mut().find(|g| g.name == group) else {
        return Err(format!("no group '{}'", group));
    };
    let present = g.members.iter().any(|m| m == user);
    match (add, present) {
        (true, true) => return Err(format!("{} is a member of {} already", user, group)),
        (false, false) => return Err(format!("{} is not a member of {}", user, group)),
        (true, false) => g.members.push(user.to_string()),
        (false, true) => g.members.retain(|m| m != user),
    }
    Ok(render(&groups))
}

fn group_path() -> &'static Path {
    Path::new(GROUP)
}

fn save(text: &str) -> Result<(), String> {
    replace(group_path(), text.as_bytes(), 0o644).map_err(|e| format!("{}: {}", GROUP, e))
}

fn primary_gids() -> Vec<u32> {
    super::all().iter().map(|u| u.gid).collect()
}

pub fn add(name: &str, gid: Option<u32>) -> Result<Group, String> {
    let files = Files::system();
    let _lock = files.lock()?;
    let (text, group) = add_to(&read_or_empty(group_path())?, name, gid, &primary_gids())?;
    save(&text)?;
    Ok(group)
}

pub fn remove(name: &str) -> Result<(), String> {
    let files = Files::system();
    let _lock = files.lock()?;
    save(&remove_from(&read_or_empty(group_path())?, name, &primary_gids())?)
}

pub fn set_member(group: &str, user: &str, add: bool) -> Result<(), String> {
    // Taking a name away must work for an account that is gone too.
    if add && lookup(user).is_none() {
        return Err(format!("no account '{}'", user));
    }
    let files = Files::system();
    let _lock = files.lock()?;
    save(&member_in(&read_or_empty(group_path())?, group, user, add)?)
}

/// An account that is removed leaves its groups.
pub fn forget(user: &str) {
    let Ok(files) = Ok::<_, String>(Files::system()) else { return };
    let Ok(_lock) = files.lock() else { return };
    let Ok(text) = read_or_empty(group_path()) else { return };
    let mut groups = parse(&text);
    groups.iter_mut().for_each(|g| g.members.retain(|m| m != user));
    let _ = save(&render(&groups));
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "root:x:0:\naudio:x:29:\nnobody:x:65534:\n";

    #[test]
    fn an_accounts_own_group_is_added_once_and_removed_by_name_and_number() {
        let text = with_own(BASE, "budi", 1001);
        assert_eq!(text, format!("{}budi:x:1001:\n", BASE));
        assert_eq!(with_own(&text, "budi", 1001), text);
        // A name or a number in use is left alone; so are the system's numbers.
        assert_eq!(with_own(&text, "other", 1001), text);
        assert_eq!(with_own(&text, "budi", 1002), text);
        assert_eq!(with_own(BASE, "x", 29), BASE);
        assert_eq!(without_own(&text, "budi", 1001), BASE);
        assert_eq!(without_own(&text, "budi", 1005), text);
        assert_eq!(without_own(BASE, "audio", 29), BASE);
    }

    #[test]
    fn groups_are_read_and_written_back() {
        let text = "root:x:0:\nstaff:x:1000:alice,bob\nbroken\nx:y\n";
        let g = parse(text);
        assert_eq!(g.len(), 2);
        assert_eq!(g[1], Group { name: "staff".into(), gid: 1000, members: vec!["alice".into(), "bob".into()] });
        assert_eq!(render(&g), "root:x:0:\nstaff:x:1000:alice,bob\n");
    }

    #[test]
    fn a_login_gets_the_main_group_and_those_it_is_a_member_of() {
        let g = parse("a:x:1000:alice\nb:x:1001:bob\nc:x:1002:alice,bob\n");
        assert_eq!(of("alice", 1500, &g), [1500, 1000, 1002]);
        assert_eq!(of("nobody", 7, &g), [7]);
        // A main group that is also listed is not repeated.
        assert_eq!(of("alice", 1000, &g), [1000, 1002]);
    }

    #[test]
    fn a_new_group_gets_the_next_number_above_the_accounts() {
        let (text, g) = add_to(BASE, "dev", None, &[1000, 1001]).unwrap();
        assert_eq!((g.name.as_str(), g.gid), ("dev", 1002));
        assert!(text.ends_with("dev:x:1002:\n"));
        let (_, h) = add_to(&text, "ops", None, &[1000]).unwrap();
        assert_eq!(h.gid, 1003);
        assert_eq!(add_to(BASE, "dev", Some(2000), &[]).unwrap().1.gid, 2000);
    }

    #[test]
    fn bad_groups_are_refused() {
        assert!(add_to(BASE, "Bad Name", None, &[]).is_err());
        assert!(add_to(BASE, "", None, &[]).is_err());
        assert!(add_to(BASE, "audio", None, &[]).unwrap_err().contains("exists"));
        assert!(add_to(BASE, "x", Some(0), &[]).is_err(), "root's number");
        assert!(add_to(BASE, "x", Some(50), &[]).is_err(), "system range");
        let (text, _) = add_to(BASE, "dev", Some(2000), &[]).unwrap();
        assert!(add_to(&text, "ops", Some(2000), &[]).unwrap_err().contains("used"));
    }

    #[test]
    fn system_groups_and_main_groups_stay() {
        let (text, _) = add_to(BASE, "dev", None, &[]).unwrap();
        assert!(remove_from(&text, "root", &[]).is_err());
        assert!(remove_from(&text, "audio", &[]).is_err());
        assert!(remove_from(&text, "dev", &[1000]).unwrap_err().contains("main group"));
        assert!(remove_from(&text, "nope", &[]).is_err());
        assert_eq!(remove_from(&text, "dev", &[]).unwrap(), BASE);
    }

    #[test]
    fn members_come_and_go() {
        let text = member_in(BASE, "audio", "alice", true).unwrap();
        assert!(text.contains("audio:x:29:alice\n"));
        let text = member_in(&text, "audio", "bob", true).unwrap();
        assert!(text.contains("audio:x:29:alice,bob\n"));
        assert!(member_in(&text, "audio", "alice", true).unwrap_err().contains("already"));
        let text = member_in(&text, "audio", "alice", false).unwrap();
        assert!(text.contains("audio:x:29:bob\n"));
        assert!(member_in(&text, "audio", "alice", false).is_err());
        assert!(member_in(&text, "nogroup", "alice", true).is_err());
    }
}
