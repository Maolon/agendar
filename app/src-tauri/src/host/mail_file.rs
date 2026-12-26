use super::{
    ApiResult, AppError, BlobExt, BlobRef, Host, ProjectSlug, Value, not_configured, read_blob,
    required_str,
};
use agendar_core::model::MailArtifact;
use std::{io, path::Path, process::Command};

impl Host {
    pub fn mail_file(&self, request: &Value) -> ApiResult<Value> {
        let project =
            ProjectSlug::parse(required_str(request, "project")?).map_err(AppError::from)?;
        let blob: BlobRef = serde_json::from_value(request["blob"].clone())
            .map_err(|_| AppError::validation("/blob", "Invalid attachment."))?;
        blob.validate("/blob").map_err(AppError::from)?;
        let reveal = match required_str(request, "action")? {
            "reveal" => true,
            "open" if blob.ext == BlobExt::Bin => false,
            _ => return Err(AppError::forbidden("Use the built-in viewer for previews.")),
        };
        let service = {
            let inner = self.lock();
            inner
                .service
                .clone()
                .ok_or_else(|| not_configured(&inner))?
        };
        let fresh = service
            .refresh(self.clock.now(), false)
            .map_err(AppError::from)?;
        let message_id = required_str(request, "message_id")?;
        let messages = fresh
            .state
            .projects
            .get(&project)
            .into_iter()
            .flat_map(|p| p.mail.values())
            .flat_map(|t| &t.messages);
        let name = messages
            .filter(|m| m.id.as_str() == message_id)
            .find_map(|m| {
                if m.attachments.iter().any(|item| item.blob == blob) {
                    return Some(format!("image.{}", blob.ext.as_str()));
                }
                m.artifacts.iter().find_map(|a| {
                    if a.blob() != Some(&blob) {
                        return None;
                    }
                    match a {
                        MailArtifact::File { name, .. }
                            if request["name"].as_str() == Some(name) =>
                        {
                            Some(name.clone())
                        }
                        MailArtifact::File { .. } => None,
                        MailArtifact::Report { title, .. } => {
                            let title = title.replace(['/', '\\', ':'], "-");
                            let suffix = format!(".{}", blob.ext.as_str());
                            Some(if title.to_ascii_lowercase().ends_with(&suffix) {
                                title
                            } else {
                                format!("{title}{suffix}")
                            })
                        }
                        MailArtifact::Video {
                            caption: Some(label),
                            ..
                        }
                        | MailArtifact::Evidence {
                            item: agendar_core::model::PulseEvidence::Image { alt: label, .. },
                        } if label
                            .to_ascii_lowercase()
                            .ends_with(&format!(".{}", blob.ext.as_str()))
                            && export_name(label).is_ok() =>
                        {
                            Some(label.clone())
                        }
                        MailArtifact::Diff { .. } => Some("changes.diff".into()),
                        _ => Some(format!("attachment.{}", blob.ext.as_str())),
                    }
                })
            })
            .ok_or_else(|| AppError::forbidden("Attachment not found in this message."))?;
        let name = export_name(&name)?;
        if !reveal && requires_reveal(name) {
            return Err(AppError::forbidden(
                "This file may run a program. Show it in the file manager instead.",
            ));
        }
        let bytes = read_blob(service.vault(), &project, &blob).map_err(AppError::from)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix("Agendar-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir().map_err(file_error)?;
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).map_err(file_error)?;
        launch(&path, reveal).map_err(file_error)?;
        self.exports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(dir);
        Ok(serde_json::json!({}))
    }
}

fn export_name(name: &str) -> ApiResult<&str> {
    if name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
        || Path::new(name).file_name() != Some(name.as_ref())
    {
        return Err(AppError::validation(
            "/name",
            "Invalid attachment filename.",
        ));
    }
    Ok(name)
}

fn requires_reveal(name: &str) -> bool {
    let name = name.trim_end_matches([' ', '.']).to_ascii_lowercase();
    matches!(
        name.rsplit('.').next(),
        Some(
            "exe"
                | "com"
                | "bat"
                | "cmd"
                | "msi"
                | "msc"
                | "scr"
                | "cpl"
                | "hta"
                | "lnk"
                | "url"
                | "pif"
                | "reg"
                | "ps1"
                | "vbs"
                | "vbe"
                | "js"
                | "jse"
                | "wsf"
                | "wsh"
                | "jar"
                | "command"
                | "app"
                | "workflow"
                | "scpt"
                | "applescript"
                | "terminal"
                | "webloc"
                | "desktop"
                | "sh"
                | "bash"
                | "zsh"
                | "py"
                | "rb"
                | "pl"
                | "html"
                | "htm"
                | "shtml"
                | "xhtml"
                | "xht"
                | "xml"
                | "xsl"
                | "xslt"
                | "svg"
                | "svgz"
                | "mht"
                | "mhtml"
                | "webarchive"
        )
    )
}

fn file_error(error: io::Error) -> AppError {
    AppError::io(format!("Cannot open attachment: {error}"))
}

fn launch(path: &Path, reveal: bool) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let status = {
        let mut command = Command::new("/usr/bin/open");
        if reveal {
            command.arg("-R");
        }
        command.arg(path).status()?
    };
    #[cfg(target_os = "windows")]
    {
        let mut command = Command::new("explorer.exe");
        if reveal {
            command.arg("/select,");
        }
        command.arg(path).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open")
        .arg(if reveal {
            path.parent().unwrap_or(path)
        } else {
            path
        })
        .status()?;
    #[cfg(unix)]
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other("No application could open this file."))
    }
}
