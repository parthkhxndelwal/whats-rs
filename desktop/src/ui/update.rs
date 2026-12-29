use egui::{Align, CornerRadius, Frame, Margin, RichText, Stroke};

use crate::app::App;
use crate::model::Action;
use crate::theme::{self, Icon};
use crate::updates::{DownloadState, NoteGroup, NoteGroupKind, ReleaseNotes};

const DIALOG_WIDTH: f32 = 560.0;
const NOTES_MAX_HEIGHT: f32 = 370.0;
const HIGHLIGHT_LIMIT: usize = 3;
const UPDATE_IDLE_GRACE_SECS: u64 = 5;

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !crate::updates::ENABLED || !app.show_update {
        return;
    }
    let Some(release) = app.update.clone() else {
        app.actions.push(Action::CloseUpdate);
        return;
    };
    let palette = app.palette;
    let locale = app.locale;
    let notes = match &app.update_notes {
        Some(Ok(notes))
            if app.update_notes_version.as_deref() == Some(release.version.as_str()) =>
        {
            notes.clone()
        }
        _ => Vec::new(),
    };
    let notes_loading = app.update_notes_loading;
    let idle_install = app.update_idle_install;
    let idle_deadline = app.update_idle_deadline;
    let idle_allowed = app.call.is_none() && app.recording.is_none() && app.camera.is_none();
    let latest_date = notes.first().map(|entry| entry.date.clone()).or_else(|| {
        release
            .published_at
            .as_deref()
            .and_then(|date| date.get(..10))
            .filter(|date| date.len() == 10)
            .map(str::to_owned)
    });
    let mut close = false;
    let frame = Frame::new()
        .fill(palette.overlay)
        .stroke(Stroke::new(1.0, palette.outline))
        .corner_radius(CornerRadius::same(theme::RADIUS + 4))
        .inner_margin(Margin::same(22))
        .shadow(palette.modal_shadow());
    egui::Window::new(crate::i18n::gettext(locale, "Update whats-rs"))
        .id(egui::Id::unique("whats-rs-update"))
        .title_bar(false)
        .resizable(false)
        .collapsible(false)
        .auto_sized()
        .frame(frame)
        .default_width(DIALOG_WIDTH)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            let width = DIALOG_WIDTH.min((ctx.content_rect().width() - 64.0).max(280.0));
            ui.set_width(width);
            ui.set_max_height((ctx.content_rect().height() - 80.0).max(240.0));

            // Title row
            ui.horizontal(|ui| {
                theme::text(
                    ui,
                    crate::i18n::gettext(locale, "whats-rs Desktop"),
                    theme::regular(12.5),
                    palette.secondary,
                );
                ui.with_layout(super::mirror::from_end(ui, Align::Center), |ui| {
                    close |= theme::icon_button(
                        ui,
                        Icon::X,
                        18.0,
                        palette.secondary,
                        palette.text,
                        &crate::i18n::gettext(locale, "Close update"),
                    )
                    .clicked();
                });
            });
            ui.add_space(6.0);
            let heading = if notes.is_empty() {
                crate::i18n::gettext(locale, "Update whats-rs").into_owned()
            } else {
                crate::i18n::gettext(locale, "What's new in {version}")
                    .replace("{version}", &release.version)
            };
            theme::text(ui, heading, theme::bold(22.0), palette.text);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let mut version_line = egui::text::LayoutJob::default();
                version_line.append(
                    env!("CARGO_PKG_VERSION"),
                    0.0,
                    egui::TextFormat::simple(theme::regular(12.5), palette.secondary),
                );
                version_line.append(
                    "  →  ",
                    0.0,
                    egui::TextFormat::simple(theme::regular(12.5), palette.secondary),
                );
                version_line.append(
                    &release.version,
                    0.0,
                    egui::TextFormat::simple(theme::medium(12.5), palette.accent),
                );
                if let Some(date) = latest_date {
                    version_line.append(
                        &format!("  ·  {date}"),
                        0.0,
                        egui::TextFormat::simple(theme::regular(12.5), palette.secondary),
                    );
                }
                ui.add(egui::Label::new(version_line).wrap().selectable(false));
            });
            ui.add_space(12.0);

            if !notes.is_empty() || notes_loading {
                egui::ScrollArea::vertical()
                    .id_salt(("whats-rs-update-notes", &release.version))
                    .max_height(NOTES_MAX_HEIGHT)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if notes.is_empty() && notes_loading {
                            ui.horizontal(|ui| {
                                theme::spinner(ui, 16.0, palette.accent);
                                theme::text(
                                    ui,
                                    crate::i18n::gettext(locale, "Loading release notes…"),
                                    theme::regular(13.5),
                                    palette.secondary,
                                );
                            });
                            return;
                        }
                        for (index, entry) in notes.iter().enumerate() {
                            if index > 0 {
                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(4.0);
                                egui::CollapsingHeader::new(
                                    RichText::new(format!("v{} · {}", entry.version, entry.date))
                                        .font(theme::semibold(13.5))
                                        .color(palette.text),
                                )
                                .id_salt(("whats-rs-update-older", &entry.version))
                                .default_open(false)
                                .show(ui, |ui| {
                                    render_release_body(ui, &palette, entry, &entry.groups);
                                });
                            } else {
                                render_latest_release(ui, &palette, entry);
                            }
                        }
                    });
                ui.add_space(8.0);
            }

            // Footer status and actions
            let mut download_action: Option<Action> = None;
            let mut install_action: Option<Action> = None;
            if let DownloadState::Failed(error) = &app.update_download {
                message(ui, locale, error, palette.danger);
                ui.add_space(6.0);
            }
            match &app.update_download {
                DownloadState::Downloading { received, total } => {
                    let checking = *total > 0 && received == total;
                    theme::text(
                        ui,
                        if checking {
                            crate::i18n::gettext(locale, "Checking download…")
                        } else {
                            crate::i18n::gettext(locale, "Downloading update…")
                        },
                        theme::medium(13.0),
                        palette.text,
                    );
                    ui.add_space(6.0);
                    if *total > 0 {
                        ui.add(
                            egui::ProgressBar::new(*received as f32 / *total as f32)
                                .fill(palette.accent)
                                .desired_height(5.0),
                        );
                        ui.add_space(4.0);
                        theme::text(
                            ui,
                            format!(
                                "{:.1} MB of {:.1} MB",
                                *received as f64 / 1_000_000.0,
                                *total as f64 / 1_000_000.0
                            ),
                            theme::regular(12.0),
                            palette.secondary,
                        );
                    } else {
                        theme::spinner(ui, 14.0, palette.accent);
                    }
                    ui.add_space(8.0);
                }
                DownloadState::Ready(_) => {
                    if idle_install {
                        ui.horizontal(|ui| {
                            theme::spinner(ui, 14.0, palette.accent);
                            let text = match (idle_allowed, idle_deadline) {
                                (false, _) => {
                                    crate::i18n::gettext(locale, "Waiting until nothing is running")
                                        .into_owned()
                                }
                                (true, Some(deadline)) => {
                                    let remaining = deadline
                                        .saturating_duration_since(std::time::Instant::now());
                                    let seconds = ((remaining.as_millis() as u64 + 999) / 1000)
                                        .min(UPDATE_IDLE_GRACE_SECS);
                                    crate::i18n::gettext(locale, "Restarting in {seconds}…")
                                        .replace("{seconds}", &seconds.to_string())
                                }
                                (true, None) => {
                                    crate::i18n::gettext(locale, "Waiting until nothing is running")
                                        .into_owned()
                                }
                            };
                            theme::text(ui, text, theme::regular(13.0), palette.secondary);
                        });
                    } else {
                        ui.horizontal(|ui| {
                            theme::icon(ui, Icon::CircleCheck, 15.0, palette.accent);
                            theme::text(
                                ui,
                                crate::i18n::gettext(locale, "Ready to restart"),
                                theme::medium(13.0),
                                palette.text,
                            );
                        });
                    }
                    ui.add_space(8.0);
                }
                DownloadState::Installing => {
                    ui.horizontal(|ui| {
                        theme::spinner(ui, 15.0, palette.accent);
                        theme::text(
                            ui,
                            crate::i18n::gettext(locale, "Preparing to restart…"),
                            theme::regular(13.5),
                            palette.text,
                        );
                    });
                    ui.add_space(8.0);
                }
                _ => match &app.update_support {
                    None => {
                        ui.horizontal(|ui| {
                            theme::spinner(ui, 15.0, palette.accent);
                            theme::text(
                                ui,
                                crate::i18n::gettext(locale, "Checking how whats-rs is installed…"),
                                theme::regular(13.0),
                                palette.secondary,
                            );
                        });
                        ui.add_space(8.0);
                    }
                    Some(Err(reason)) => {
                        message(ui, locale, reason, palette.secondary);
                        ui.add_space(8.0);
                    }
                    Some(Ok(_)) => {
                        download_action = Some(Action::DownloadUpdate);
                    }
                },
            }

            ui.separator();
            ui.add_space(4.0);
            super::mirror::horizontal(ui, locale.rtl(), |ui| {
                ui.add(egui::Hyperlink::from_label_and_url(
                    RichText::new("GitHub")
                        .font(theme::medium(13.0))
                        .color(palette.secondary),
                    &release.url,
                ));
                ui.with_layout(super::mirror::from_end(ui, Align::Center), |ui| match &app
                    .update_download
                {
                    DownloadState::Ready(_) if idle_install => {
                        if theme::pill_button(
                            ui,
                            &palette,
                            &crate::i18n::gettext(locale, "Cancel"),
                            false,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::CancelIdleInstallUpdate);
                        }
                    }
                    DownloadState::Ready(_) => {
                        if theme::pill_button(
                            ui,
                            &palette,
                            &crate::i18n::gettext(locale, "Install when idle"),
                            false,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::QueueIdleInstallUpdate);
                        }
                        ui.add_space(6.0);
                        if theme::pill_button(
                            ui,
                            &palette,
                            &crate::i18n::gettext(locale, "Restart now"),
                            true,
                        )
                        .clicked()
                        {
                            install_action = Some(Action::InstallUpdate);
                        }
                    }
                    DownloadState::Installing => {}
                    DownloadState::Downloading { .. } => {
                        if theme::pill_button(
                            ui,
                            &palette,
                            &crate::i18n::gettext(locale, "Background"),
                            false,
                        )
                        .clicked()
                        {
                            app.actions.push(Action::CloseUpdate);
                        }
                    }
                    _ => {
                        if let Some(action) = download_action {
                            let label = if matches!(app.update_download, DownloadState::Failed(_)) {
                                crate::i18n::gettext(locale, "Retry download")
                            } else {
                                crate::i18n::gettext(locale, "Download update")
                            };
                            if theme::pill_button(ui, &palette, &label, true).clicked() {
                                app.actions.push(action);
                            }
                        }
                    }
                });
            });
            if let Some(action) = install_action {
                app.actions.push(action);
            }
        });
    if close {
        app.actions.push(Action::CloseUpdate);
    }
}

fn render_latest_release(
    ui: &mut egui::Ui,
    palette: &crate::theme::Palette,
    release: &ReleaseNotes,
) {
    let (highlights, groups) = split_highlights(release);
    if let Some(title) = &release.title {
        theme::paragraph(ui, title, theme::semibold(15.5), palette.text);
        ui.add_space(6.0);
    }
    if let Some(intro) = &release.intro {
        for paragraph in intro.split("\n\n") {
            rich_paragraph(ui, palette, paragraph, 13.5, palette.secondary);
            ui.add_space(6.0);
        }
    }
    for (kind, bullet) in &highlights {
        ui.horizontal_wrapped(|ui| {
            theme::icon(ui, highlight_icon(*kind), 16.0, palette.accent);
            ui.add_space(2.0);
            rich_paragraph(ui, palette, bullet, 13.5, palette.text);
        });
        ui.add_space(8.0);
    }
    let open_first = highlights.is_empty();
    for (index, group) in groups
        .into_iter()
        .filter(|group| !group.bullets.is_empty())
        .enumerate()
    {
        egui::CollapsingHeader::new(
            RichText::new(format!("{}  {}", group.kind.label(), group.bullets.len()))
                .font(theme::medium(13.0))
                .color(palette.text),
        )
        .id_salt(("whats-rs-update-group", &release.version, group.kind.key()))
        .default_open(open_first && index == 0)
        .show(ui, |ui| {
            render_bullets(ui, palette, &group.bullets);
        });
    }
}

fn render_release_body(
    ui: &mut egui::Ui,
    palette: &crate::theme::Palette,
    release: &ReleaseNotes,
    groups: &[NoteGroup],
) {
    if let Some(title) = &release.title {
        theme::paragraph(ui, title, theme::semibold(14.0), palette.text);
        ui.add_space(4.0);
    }
    if let Some(intro) = &release.intro {
        rich_paragraph(ui, palette, intro, 13.0, palette.secondary);
        ui.add_space(4.0);
    }
    for group in groups.iter().filter(|group| !group.bullets.is_empty()) {
        egui::CollapsingHeader::new(
            RichText::new(format!("{}  {}", group.kind.label(), group.bullets.len()))
                .font(theme::medium(13.0))
                .color(palette.text),
        )
        .id_salt((
            "whats-rs-update-older-group",
            &release.version,
            group.kind.key(),
        ))
        .default_open(false)
        .show(ui, |ui| {
            render_bullets(ui, palette, &group.bullets);
        });
    }
}

fn render_bullets(ui: &mut egui::Ui, palette: &crate::theme::Palette, bullets: &[String]) {
    for bullet in bullets {
        ui.horizontal_wrapped(|ui| {
            theme::text(ui, "•", theme::regular(13.0), palette.secondary);
            rich_paragraph(ui, palette, bullet, 13.0, palette.text);
        });
        ui.add_space(3.0);
    }
}

fn split_highlights(release: &ReleaseNotes) -> (Vec<(NoteGroupKind, String)>, Vec<NoteGroup>) {
    let mut highlights = Vec::new();
    let mut groups = Vec::new();
    for group in &release.groups {
        let mut bullets = Vec::new();
        for bullet in &group.bullets {
            if highlights.len() < HIGHLIGHT_LIMIT && bullet.starts_with("**") {
                highlights.push((group.kind, bullet.clone()));
            } else {
                bullets.push(bullet.clone());
            }
        }
        groups.push(NoteGroup {
            kind: group.kind,
            bullets,
        });
    }
    (highlights, groups)
}

fn highlight_icon(kind: NoteGroupKind) -> Icon {
    match kind {
        NoteGroupKind::New => Icon::Star,
        NoteGroupKind::Improvements => Icon::Highlighter,
        NoteGroupKind::Fixes => Icon::CircleCheck,
        NoteGroupKind::Misc => Icon::Info,
    }
}

/// Render inline `**bold**` segments; returns an accessible plain-text string.
fn rich_job(
    text: &str,
    palette: &crate::theme::Palette,
    size: f32,
    color: egui::Color32,
    width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let mut bold = false;
    for (index, part) in text.split("**").enumerate() {
        let _ = index;
        if part.is_empty() {
            bold = !bold;
            continue;
        }
        let format = if bold {
            egui::TextFormat::simple(theme::semibold(size), palette.text)
        } else {
            egui::TextFormat::simple(theme::regular(size), color)
        };
        job.append(part, 0.0, format);
        bold = !bold;
    }
    job
}

fn rich_paragraph(
    ui: &mut egui::Ui,
    palette: &crate::theme::Palette,
    text: &str,
    size: f32,
    color: egui::Color32,
) {
    let width = ui.available_width().max(80.0);
    let job = rich_job(text, palette, size, color, width);
    ui.add(egui::Label::new(job).wrap().selectable(false));
}

fn message(ui: &mut egui::Ui, locale: crate::i18n::Locale, text: &str, color: egui::Color32) {
    let text = readable(locale, text);
    let line = super::widgets::line(
        ui,
        &text,
        theme::regular(14.0),
        color,
        ui.available_width(),
        MESSAGE_LINES,
    );
    let (rect, _) = ui.allocate_exact_size(line.size(), egui::Sense::hover());
    line.paint(ui, rect.min, color);
}

/// The most lines an update error takes in the dialog.
const MESSAGE_LINES: usize = 4;

/// An update error as the dialog shows it. A server that answers with an
/// error page hands back its whole HTML, which filled the window with code
/// and covered the composer; that becomes a plain sentence.
fn readable(locale: crate::i18n::Locale, text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    if lower.contains("<html") || lower.contains("<!doctype") || lower.contains("<script") {
        return crate::i18n::gettext(
            locale,
            "The update server answered with an error page. Try again later.",
        )
        .into_owned();
    }
    text.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_page_becomes_a_sentence() {
        let locale = crate::i18n::Locale::English;
        let page = "error 502: <!DOCTYPE html><html><body><script>x()</script></body></html>";
        assert_eq!(
            readable(locale, page),
            "The update server answered with an error page. Try again later."
        );
        assert_eq!(readable(locale, " timed out \n"), "timed out");
    }

    #[test]
    fn the_first_three_bold_bullets_become_highlights_and_stay_out_of_groups() {
        let release = ReleaseNotes {
            version: "1.0.0".into(),
            date: "2026-12-29".into(),
            title: Some("Title".into()),
            intro: None,
            groups: vec![
                NoteGroup {
                    kind: NoteGroupKind::New,
                    bullets: vec![
                        "**First:** one".into(),
                        "plain new".into(),
                        "**Second:** two".into(),
                    ],
                },
                NoteGroup {
                    kind: NoteGroupKind::Fixes,
                    bullets: vec![
                        "**Third:** three".into(),
                        "**Fourth:** stays grouped".into(),
                    ],
                },
            ],
        };
        let (highlights, groups) = split_highlights(&release);
        assert_eq!(highlights.len(), 3);
        assert_eq!(
            highlights[2],
            (NoteGroupKind::Fixes, "**Third:** three".into())
        );
        assert_eq!(groups[0].bullets, vec!["plain new".to_owned()]);
        assert_eq!(
            groups[1].bullets,
            vec!["**Fourth:** stays grouped".to_owned()]
        );
    }
}
