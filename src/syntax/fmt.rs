use alloc::string::String;

pub fn push_dec(out: &mut String, mut v: usize) {
    let mut buf = [0u8; 20];
    let mut n = 0;
    loop {
        buf[n] = b'0' + (v % 10) as u8;
        v /= 10;
        n += 1;
        if v == 0 {
            break;
        }
    }
    while n > 0 {
        n -= 1;
        out.push(buf[n] as char);
    }
}

pub fn push_hex(out: &mut String, mut v: u32) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut buf = [0u8; 8];
    let mut n = 0;
    loop {
        buf[n] = HEX[(v & 0xF) as usize];
        v >>= 4;
        n += 1;
        if v == 0 {
            break;
        }
    }
    while n > 0 {
        n -= 1;
        out.push(buf[n] as char);
    }
}

pub fn push_hex4(out: &mut String, v: u32) {
    let mut digits = 1;
    let mut rest = v;
    while rest > 0xF {
        rest >>= 4;
        digits += 1;
    }
    for _ in digits..4 {
        out.push('0');
    }
    push_hex(out, v);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render<T: Copy>(f: fn(&mut String, T), v: T) -> String {
        let mut s = String::new();
        f(&mut s, v);
        s
    }

    #[test]
    fn matches_the_format_macro_it_replaces() {
        for v in [0u32, 1, 9, 10, 255, 4096, 65535, 65536, 0x10FFFF, u32::MAX] {
            assert_eq!(render(push_dec, v as usize), alloc::format!("{}", v));
            assert_eq!(render(push_hex, v), alloc::format!("{:X}", v));
            assert_eq!(render(push_hex4, v), alloc::format!("{:04X}", v));
        }
        assert_eq!(
            render(push_dec, usize::MAX),
            alloc::format!("{}", usize::MAX)
        );
    }
}
