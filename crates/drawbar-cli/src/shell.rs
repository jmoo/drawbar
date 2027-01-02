//! Words as a shell reads them back, for the commands a message prints.

/// The shell a printed command is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shell {
    /// Any POSIX shell.
    Posix,
    /// Windows PowerShell 5.1 and PowerShell 7.
    #[cfg_attr(not(windows), allow(dead_code))]
    PowerShell,
}

const HERE: Shell = match cfg!(windows) {
    true => Shell::PowerShell,
    false => Shell::Posix,
};

/// `word` as one argument: in single quotes unless the shell reads every character in it
/// as itself. It reaches the command whole only where it [`survives`].
pub(crate) fn quoted(word: &str) -> String {
    quoted_for(HERE, word)
}

fn quoted_for(shell: Shell, word: &str) -> String {
    let plain = |c: char| {
        c.is_ascii_alphanumeric()
            || "/._-:".contains(c)
            || (shell == Shell::PowerShell && c == '\\')
    };
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_string();
    }
    let mut out = String::from("'");
    for c in word.chars() {
        match (shell, c) {
            (Shell::Posix, '\'') => out.push_str(r"'\''"),
            // PowerShell ends a quoted word at a curly quote too.
            (Shell::PowerShell, '\'' | '\u{2018}'..='\u{201b}') => out.extend([c, c]),
            _ => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Whether a command printed on a terminal and copied back can hold `word`.
pub(crate) fn survives(word: &str) -> bool {
    survives_in(HERE, word)
}

fn survives_in(shell: Shell, word: &str) -> bool {
    // Windows PowerShell 5.1 passes a program its arguments with `"` unescaped, and puts
    // one holding a space in `"` without escaping a `\` before the last.
    let altered = shell == Shell::PowerShell
        && (word.contains('"') || (word.ends_with('\\') && word.contains(char::is_whitespace)));
    !altered && !word.chars().any(char::is_control)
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

    #[test]
    fn powershell_doubles_every_quote_that_ends_a_word() {
        let quoted = |word| quoted_for(Shell::PowerShell, word);
        assert_eq!(quoted(r"C:\gig\a.ne5p"), r"C:\gig\a.ne5p");
        assert_eq!(quoted("it's.wav"), "'it''s.wav'");
        assert_eq!(quoted("a\u{2018}b"), "'a\u{2018}\u{2018}b'");
        assert_eq!(quoted("O\u{2019}Connor"), "'O\u{2019}\u{2019}Connor'");
        assert_eq!(quoted("a\u{201a}b"), "'a\u{201a}\u{201a}b'");
        assert_eq!(quoted("a\u{201b}b"), "'a\u{201b}\u{201b}b'");
    }

    #[test]
    fn powershell_loses_a_double_quote_and_a_backslash_closing_spaced_words() {
        let survives = |word| survives_in(Shell::PowerShell, word);
        for word in [r"C:\", r"C:\a b\c", r"ab\", "O\u{2019}Connor", "two words"] {
            assert!(survives(word), "{word:?}");
        }
        for word in ["A\"B", r"\\host\my share\", "a\nb"] {
            assert!(!survives(word), "{word:?}");
        }
        assert!(survives_in(Shell::Posix, "A\"B"));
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
    fn a_word_a_terminal_would_act_on_does_not_survive() {
        assert!(survives("Bass (2.0) 'Übung'"));
        for word in ["a\nb", "a\u{1b}[2J", "a\0"] {
            assert!(!survives(word), "{word:?}");
        }
    }
}
