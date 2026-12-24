use alloc::string::String;

enum Ref<'a> {
    Number(usize),
    Named(&'a str),
}

struct CapRef<'a> {
    cap: Ref<'a>,
    end: usize,
}

pub fn interpolate(
    mut replacement: &str,
    mut append: impl FnMut(usize, &mut String),
    mut name_to_index: impl FnMut(&str) -> Option<usize>,
    dst: &mut String,
) {
    while !replacement.is_empty() {
        match replacement.find('$') {
            None => break,
            Some(i) => {
                dst.push_str(&replacement[..i]);
                replacement = &replacement[i..];
            }
        }
        if replacement.as_bytes().get(1).is_some_and(|&b| b == b'$') {
            dst.push('$');
            replacement = &replacement[2..];
            continue;
        }
        let cap_ref = match find_cap_ref(replacement.as_bytes()) {
            Some(r) => r,
            None => {
                dst.push('$');
                replacement = &replacement[1..];
                continue;
            }
        };
        replacement = &replacement[cap_ref.end..];
        match cap_ref.cap {
            Ref::Number(i) => append(i, dst),
            Ref::Named(name) => {
                if let Some(i) = name_to_index(name) {
                    append(i, dst);
                }
            }
        }
    }
    dst.push_str(replacement);
}

pub fn no_expansion(replacement: &str) -> bool {
    !replacement.as_bytes().contains(&b'$')
}

fn find_cap_ref(rep: &[u8]) -> Option<CapRef<'_>> {
    if rep.len() <= 1 || rep[0] != b'$' {
        return None;
    }
    let i = 1;
    if rep[i] == b'{' {
        return find_cap_ref_braced(rep, i + 1);
    }
    // Unbraced `$1a` is named group `1a` (longest `[0-9A-Za-z_]` run), not `$1` + "a".
    let mut end = i;
    while rep.get(end).copied().is_some_and(is_valid_cap_letter) {
        end += 1;
    }
    if end == i {
        return None;
    }
    let cap = core::str::from_utf8(&rep[i..end]).expect("ASCII is valid UTF-8");
    Some(CapRef {
        cap: parse_ref(cap),
        end,
    })
}

fn find_cap_ref_braced(rep: &[u8], start: usize) -> Option<CapRef<'_>> {
    let mut i = start;
    while rep.get(i).is_some_and(|&b| b != b'}') {
        i += 1;
    }
    if rep.get(i) != Some(&b'}') {
        return None;
    }
    let cap = core::str::from_utf8(&rep[start..i]).ok()?;
    Some(CapRef {
        cap: parse_ref(cap),
        end: i + 1,
    })
}

fn parse_ref(cap: &str) -> Ref<'_> {
    match cap.parse::<usize>() {
        Ok(i) => Ref::Number(i),
        Err(_) => Ref::Named(cap),
    }
}

fn is_valid_cap_letter(b: u8) -> bool {
    matches!(b, b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'_')
}
