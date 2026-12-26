use std::{env, path::PathBuf, process::ExitCode};

#[derive(Debug, PartialEq, Eq)]
struct FormatArgs {
    inplace: bool,
    files: Vec<PathBuf>,
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<FormatArgs, String> {
    let mut inplace = false;
    let mut files = Vec::new();
    let mut iter = args.into_iter().peekable();

    if iter.peek().is_some_and(|arg| arg == "format") {
        let _ = iter.next();
    }

    for arg in iter {
        if arg == "-i" || arg == "--inplace" {
            inplace = true;
        } else if arg.starts_with('-') {
            return Err(format!("Unknown flag: {arg}"));
        } else {
            files.push(PathBuf::from(arg));
        }
    }

    Ok(FormatArgs { inplace, files })
}

#[tracing::instrument(level = "info", skip_all)]
fn main() -> ExitCode {
    let parsed = match parse_args(env::args().skip(1)) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("slint_fmt error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if parsed.files.is_empty() {
        return ExitCode::SUCCESS;
    }

    if let Err(err) = slint_fmt_lib::fmt::tool::run(&parsed.files, parsed.inplace) {
        eprintln!("slint_fmt failed: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_args_format_subcommand_inplace() {
        let args = vec![
            "format".to_string(),
            "-i".to_string(),
            "ui/slint/src/app.slint".to_string(),
        ];

        let parsed = parse_args(args).unwrap();

        assert!(parsed.inplace);
        assert_eq!(parsed.files, vec![PathBuf::from("ui/slint/src/app.slint")]);
    }

    #[test]
    fn test_parse_args_stdout_without_subcommand() {
        let args = vec!["ui/slint/src/app.slint".to_string()];

        let parsed = parse_args(args).unwrap();

        assert!(!parsed.inplace);
        assert_eq!(parsed.files, vec![PathBuf::from("ui/slint/src/app.slint")]);
    }

    #[test]
    fn test_parse_args_rejects_unknown_flag() {
        let args = vec!["format".to_string(), "--bogus".to_string()];

        let parsed = parse_args(args);

        assert!(parsed.is_err());
    }
}
