//! The UUID of an ext2/3/4 file system, as `blkid` and GRUB write it. `moolux` includes
//! this file too: what `frugal setup` writes is what init must find.

/// `head` is at least the first 1144 bytes of the device.
pub fn ext_uuid(head: &[u8]) -> Option<String> {
    if head.len() < 1144 || head[1080..1082] != [0x53, 0xEF] {
        return None;
    }
    let hex: String = head[1128..1144].iter().map(|b| format!("{:02x}", b)).collect();
    Some(format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]))
}
