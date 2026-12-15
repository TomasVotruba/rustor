//! PHP's fnmatch().

/// fnmatch() without flags: `*` matches any run of bytes, `/` included, `?` any one byte.
pub fn fnmatch(pattern: &[u8], subject: &[u8]) -> bool {
    let (mut p, mut s) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while s < subject.len() {
        match pattern.get(p) {
            Some(b'*') => {
                backtrack = Some((p, s));
                p += 1;
            }
            Some(&byte) if byte == b'?' || byte == subject[s] => {
                p += 1;
                s += 1;
            }
            _ => match backtrack {
                Some((star, matched)) => {
                    p = star + 1;
                    s = matched + 1;
                    backtrack = Some((star, matched + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&byte| byte == b'*')
}

#[cfg(test)]
mod tests {
    use super::fnmatch;

    #[test]
    fn fnmatches() {
        assert!(fnmatch(b"*/a/*.php", b"/x/y/a/b.php"));
        assert!(fnmatch(b"a?c", b"abc"));
        assert!(!fnmatch(b"a*d", b"abc"));
        assert!(fnmatch(b"*", b""));
    }
}
