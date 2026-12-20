//! Parse only explicit, ordered trailing mod pairs. Paths stay as OS strings.
use std::ffi::OsString;

/// Return the original positional arguments and the mods in their declared order.
pub(super) fn split(args: &[OsString]) -> Result<(&[OsString], Vec<String>), &'static str> {
    let first = args.iter().position(|s| s == "--mod").unwrap_or(args.len());
    let (positional, flags) = args.split_at(first);
    let (pairs, tail) = flags.as_chunks::<2>();
    if !tail.is_empty() {
        return Err("expected --mod <name> after positional arguments");
    }
    let mut mods = Vec::with_capacity(pairs.len());
    for [flag, name] in pairs {
        let value = name.to_str().ok_or("expected a UTF-8 mod name")?;
        if flag != "--mod" || value.is_empty() || value.starts_with("--") {
            return Err("expected --mod <name> after positional arguments");
        }
        mods.push(value.to_owned());
    }
    Ok((positional, mods))
}
