//! ROLE: The XDG autostart entry that starts the Linux resident at login
//! (`~/.config/autostart/shotoshot.desktop`): the same text `packaging/linux/install.sh` writes,
//! so that switching "Start at login" off then on gives back what the install made.
//! OWNER: The Linux Settings window writes and removes it; install.sh writes it at the first
//! install and keeps the user's choice on an update; uninstall.sh removes it.
//! INVARIANTS: Pure text, tested on every system against install.sh itself.

/// The file name, in the `autostart` folder of the configuration home.
pub const FILE: &str = "shotoshot.desktop";

/// `program` as one quoted `Exec=` argument, escaped as install.sh does: the Desktop Entry
/// rules unescape the line once, then the quoted argument, so `\` becomes four backslashes,
/// `"` `` ` `` `$` take two, and `%` doubles.
pub fn exec_argument(program: &str) -> String {
    let mut quoted = String::from("\"");
    for c in program.chars() {
        match c {
            '\\' => quoted.push_str("\\\\\\\\"),
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// The entry that starts `program` (the resident, no argument) at login.
pub fn entry(program: &str) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Shotoshot\nExec={}\nIcon=shotoshot\nNoDisplay=true\n",
        exec_argument(program)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The heredoc of install.sh that writes the autostart entry, `$exec_bin` left as is.
    fn install_sh_entry() -> String {
        let script = include_str!("../../../packaging/linux/install.sh");
        let start = script
            .find("cat > \"$autostart/shotoshot.desktop\" <<EOF\n")
            .expect("install.sh writes the autostart entry");
        let body = &script[start..];
        let body = &body[body.find('\n').unwrap() + 1..];
        let end = body.find("\nEOF").expect("its heredoc ends");
        format!("{}\n", &body[..end])
    }

    #[test]
    fn the_entry_is_the_one_install_sh_writes() {
        let marker = "MARKER";
        let ours = entry(marker).replace(&exec_argument(marker), "$exec_bin");
        assert_eq!(ours, install_sh_entry());
    }

    #[test]
    fn the_program_is_quoted_and_escaped_as_install_sh_does() {
        assert_eq!(exec_argument("/home/a/b"), "\"/home/a/b\"");
        // The odd home of packaging/test-linux-install.sh, and a percent.
        assert_eq!(
            exec_argument(r#"/h/odd "home" $x back\slash 5%"#),
            r#""/h/odd \\"home\\" \\$x back\\\\slash 5%%""#
        );
        assert_eq!(exec_argument("a`b"), "\"a\\\\`b\"");
    }
}
