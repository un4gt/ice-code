use std::ffi::OsString;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    VerifyPayload,
    Passthrough(Vec<OsString>),
    Interactive(Vec<OsString>),
}

pub(crate) fn parse_args(args: impl IntoIterator<Item = OsString>) -> Mode {
    let raw: Vec<OsString> = args.into_iter().collect();
    if raw.len() == 1 && raw[0] == "--verify-payload" {
        return Mode::VerifyPayload;
    }

    let mut passthrough = false;
    for arg in &raw {
        let text = arg.to_string_lossy();
        if text == "--" {
            break;
        }
        if matches!(
            text.as_ref(),
            "-s" | "--silent" | "-t" | "--installto" | "-h" | "--help" | "-V" | "--version"
        ) || text.starts_with("--installto=")
            || text.starts_with("-t=")
        {
            passthrough = true;
            break;
        }
    }

    if passthrough {
        Mode::Passthrough(raw)
    } else {
        Mode::Interactive(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn recognizes_verify_passthrough_and_interactive_modes() {
        assert_eq!(parse_args(os(&["--verify-payload"])), Mode::VerifyPayload);
        assert_eq!(
            parse_args(os(&["--silent"])),
            Mode::Passthrough(os(&["--silent"]))
        );
        assert_eq!(
            parse_args(os(&["--installto", r"D:\Apps\IceCode"])),
            Mode::Passthrough(os(&["--installto", r"D:\Apps\IceCode"]))
        );
        assert_eq!(
            parse_args(os(&["-t=D:\\Apps\\IceCode"])),
            Mode::Passthrough(os(&["-t=D:\\Apps\\IceCode"]))
        );
        assert_eq!(
            parse_args(os(&["--verbose"])),
            Mode::Interactive(os(&["--verbose"]))
        );
        assert_eq!(
            parse_args(os(&["--", "--silent"])),
            Mode::Interactive(os(&["--", "--silent"]))
        );
    }
}
