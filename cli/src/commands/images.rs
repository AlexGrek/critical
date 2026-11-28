use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::OutputFormat;
use crate::api::{self, to_api_kind};
use crate::context;

const PRINCIPAL_MEDIA_KINDS: &[&str] =
    &["users", "groups", "service_accounts", "pipeline_accounts"];

pub async fn list_images(project: &str, format: OutputFormat) -> Result<()> {
    let ctx = context::require_current()?;
    let value = api::list_project_images(&ctx.url, &ctx.token, project).await?;

    match format {
        OutputFormat::Yaml => print!("{}", serde_yaml::to_string(&value)?),
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&value)?),
        OutputFormat::Table => {
            let items = value
                .get("items")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if items.is_empty() {
                println!("No images found.");
                return Ok(());
            }
            print_images_table(items);
        }
    }
    Ok(())
}

pub async fn upload_image(project: &str, file: &Path, format: OutputFormat) -> Result<()> {
    if !file.exists() {
        bail!(
            "failed to read file {}: file does not exist",
            file.display()
        );
    }
    let ctx = context::require_current()?;
    let value = api::upload_project_image(&ctx.url, &ctx.token, project, file).await?;

    match format {
        OutputFormat::Yaml => print!("{}", serde_yaml::to_string(&value)?),
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&value)?),
        OutputFormat::Table => {
            let id = value
                .get("ulid")
                .or_else(|| value.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("-");
            let url = value.get("url").and_then(Value::as_str).unwrap_or("-");
            let bytes = value
                .get("total_size_bytes")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            println!("image/{id} uploaded ({bytes} bytes)");
            println!("markdown: ![image]({url}?size=preview)");
        }
    }
    Ok(())
}

pub async fn download_image(
    project: &str,
    id: &str,
    size: Option<&str>,
    output_path: &Path,
) -> Result<()> {
    if let Some(s) = size {
        match s {
            "small" | "preview" | "large" | "thumb" => {}
            _ => bail!("invalid size '{s}' (expected: small, preview, large, thumb)"),
        }
    }

    let ctx = context::require_current()?;
    let bytes = api::download_project_image(&ctx.url, &ctx.token, project, id, size).await?;

    if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory {}", parent.display()))?;
    }
    std::fs::write(output_path, &bytes)
        .with_context(|| format!("failed to write {}", output_path.display()))?;

    eprintln!(
        "Downloaded {} bytes to {}",
        bytes.len(),
        output_path.display()
    );
    Ok(())
}

pub async fn delete_image(project: &str, id: &str) -> Result<()> {
    let ctx = context::require_current()?;
    api::delete_project_image(&ctx.url, &ctx.token, project, id).await?;
    println!("image/{id} deleted");
    Ok(())
}

pub async fn upload_media(
    kind: &str,
    id: &str,
    upload_type: &str,
    file: &Path,
    format: OutputFormat,
) -> Result<()> {
    let api_kind = to_api_kind(kind);
    if !PRINCIPAL_MEDIA_KINDS.contains(&api_kind.as_str()) {
        bail!(
            "unsupported principal kind '{}' (expected: users, groups, service_accounts, pipeline_accounts)",
            kind
        );
    }
    match upload_type {
        "avatar" | "wallpaper" => {}
        _ => bail!("invalid upload type '{upload_type}' (expected: avatar or wallpaper)"),
    }
    if !file.exists() {
        bail!(
            "failed to read file {}: file does not exist",
            file.display()
        );
    }

    let ctx = context::require_current()?;
    let value =
        api::upload_principal_media(&ctx.url, &ctx.token, &api_kind, id, upload_type, file).await?;

    match format {
        OutputFormat::Yaml => print!("{}", serde_yaml::to_string(&value)?),
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&value)?),
        OutputFormat::Table => {
            let ulid = value.get("ulid").and_then(Value::as_str).unwrap_or("-");
            println!("{api_kind}/{id} {upload_type} uploaded (ulid: {ulid})");
        }
    }
    Ok(())
}

fn print_images_table(items: &[Value]) {
    let headers = ["ID", "DIMENSIONS", "SIZE", "OWNER", "FILENAME"];
    let mut rows: Vec<[String; 5]> = Vec::with_capacity(items.len());

    for item in items {
        let id = item
            .get("id")
            .or_else(|| item.get("ulid"))
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_string();
        let dims = match (
            item.get("width").and_then(Value::as_u64),
            item.get("height").and_then(Value::as_u64),
        ) {
            (Some(w), Some(h)) => format!("{w}x{h}"),
            _ => "-".to_string(),
        };
        let size = item
            .get("total_size_bytes")
            .and_then(Value::as_u64)
            .map(format_bytes)
            .unwrap_or_else(|| "-".to_string());
        let owner = item
            .get("owner")
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_string();
        let filename = item
            .get("original_filename")
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_string();
        rows.push([id, dims, size, owner, filename]);
    }

    let mut widths = headers.map(str::len);
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            if cell.len() > widths[i] {
                widths[i] = cell.len();
            }
        }
    }

    println!(
        "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
        headers[0],
        headers[1],
        headers[2],
        headers[3],
        headers[4],
        w0 = widths[0],
        w1 = widths[1],
        w2 = widths[2],
        w3 = widths[3],
    );
    for row in &rows {
        println!(
            "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3],
        );
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MiB", bytes as f64 / (1024.0 * 1024.0))
    }
}
