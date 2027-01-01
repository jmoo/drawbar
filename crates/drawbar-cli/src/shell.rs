//! Words as a shell reads them back, for the commands a message prints.

/// `word` as one argument: in single quotes unless the shell reads every character in it
/// as itself. A POSIX shell's quoting, and PowerShell's on Windows.
pub(crate) fn quoted(word: &str) -> String {
    const PLAIN: &str = if cfg!(windows) { "/\\._-:" } else { "/._-:" };
    const QUOTE: &str = if cfg!(windows) { "''" } else { r"'\''" };

    let plain = |c: char| c.is_ascii_alphanumeric() || PLAIN.contains(c);
    match !word.is_empty() && word.chars().all(plain) {
        true => word.to_string(),
        false => format!("'{}'", word.replace('\'', QUOTE)),
    }
}

/// Whether a command printed on a terminal and copied back still holds `word`.
pub(crate) fn printable(word: &str) -> bool {
    !word.chars().any(char::is_control)
}

/// The arguments a POSIX shell passes for `line`.
#[cfg(all(test, unix))]
pub(crate) fn read_back(line: &str) -> Vec<String> {
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("printf '%s\\0' {line}"))
        .output()
        .expect("a shell runs");
    assert!(out.status.success(), "{line}");
    let said = String::from_utf8(out.stdout).expect("UTF-8 words");
    let said = said.strip_suffix('\0').expect("a word");
    said.split('\0').map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_quoted_where_a_shell_would_split_it() {
        assert_eq!(quoted("out/C4.wav"), "out/C4.wav");
        assert_eq!(
            quoted("out/Upright Piano/C4.wav"),
            "'out/Upright Piano/C4.wav'"
        );
        assert_eq!(quoted(""), "''");
    }

    #[cfg(windows)]
    #[test]
    fn powershell_doubles_a_quote_and_takes_a_backslash_as_itself() {
        assert_eq!(quoted(r"C:\gig\a.ne5p"), r"C:\gig\a.ne5p");
        assert_eq!(quoted("it's.wav"), "'it''s.wav'");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_reads_back_the_word_that_was_quoted() {
        for word in [
            "plain",
            "",
            "two words",
            r"a\b",
            r"ends in \",
            "it's",
            "$HOME `id` $(id) \"x\"",
            "*?[a]{b,c}~!#&|;<>()",
            "-rescue",
            "Übung",
        ] {
            assert_eq!(read_back(&quoted(word)), [word]);
        }
    }

    #[test]
    fn a_word_a_terminal_would_act_on_is_not_printable() {
        assert!(printable("Bass (2.0) 'Übung'"));
        for word in ["a\nb", "a\u{1b}[2J", "a\0"] {
            assert!(!printable(word), "{word:?}");
        }
    }
}
