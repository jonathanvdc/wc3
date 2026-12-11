//! Rewrite declared external paths with a literal prefix replacement.
mod support;
use clap::{builder::NonEmptyStringValueParser, Parser};
use std::path::PathBuf;
use std::str::{from_utf8, Utf8Error};
use support::{load, save, Result as ToolResult};
use wc3::model::formats::mdlx::resources::{ResourceEdit, ResourceValue};
use wc3::model::formats::mdlx::FixedText;

#[derive(Parser)]
#[command(about = "Rewrite declared model paths with a case-sensitive prefix replacement")]
struct Args {
    /// Input MDX or MDL model.
    input: PathBuf,
    /// Output model; its .mdx or .mdl extension selects the format.
    output: PathBuf,
    /// Nonempty prefix to replace.
    #[arg(value_parser = NonEmptyStringValueParser::new())]
    from_prefix: String,
    /// Replacement prefix; may be empty.
    to_prefix: String,
}

fn main() -> ToolResult<()> {
    let args = Args::parse();
    let mut model = load(&args.input)?;
    let report = model.rewrite_resources(|reference| match reference.value {
        ResourceValue::Path(path) => repath(path, &args.from_prefix, &args.to_prefix),
        ResourceValue::ReplaceableId(_) => Ok(ResourceEdit::Keep),
    })?;
    for change in &report.changes {
        eprintln!("{}: {} -> {}", change.location, change.before, change.after);
    }
    save(&model, &args.output)?;
    eprintln!("Rewrote {} paths", report.changes.len());
    Ok(())
}

fn repath(path: &FixedText<260>, from: &str, to: &str) -> Result<ResourceEdit, Utf8Error> {
    if from == to {
        return Ok(ResourceEdit::Keep);
    }
    let bytes = path.as_bytes();
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    match bytes[..end].strip_prefix(from.as_bytes()) {
        Some(suffix) => Ok(ResourceEdit::SetPath(format!("{to}{}", from_utf8(suffix)?))),
        None => Ok(ResourceEdit::Keep),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_replacement_uses_exact_path_bytes() {
        let mut path = FixedText::default();
        path.set_bytes(b"Textures\\\xffuad.blp").unwrap();
        assert!(repath(&path, "Textures\\", "Custom\\").is_err());
        assert_eq!(
            repath(&path, "Textures\\", "Textures\\").unwrap(),
            ResourceEdit::Keep
        );
        assert_eq!(
            repath(&path, "Textures\\\u{fffd}", "Custom\\").unwrap(),
            ResourceEdit::Keep
        );
        assert_eq!(
            repath(&path, "Other\\", "Custom\\").unwrap(),
            ResourceEdit::Keep
        );

        path.set_text("Textures\\Quad.blp").unwrap();
        assert_eq!(
            repath(&path, "Textures\\", "Custom\\").unwrap(),
            ResourceEdit::SetPath("Custom\\Quad.blp".into())
        );
        path.set_text("Textures\\\u{fffd}uad.blp").unwrap();
        assert_eq!(
            repath(&path, "Textures\\\u{fffd}", "Custom\\").unwrap(),
            ResourceEdit::SetPath("Custom\\uad.blp".into())
        );
    }
}
