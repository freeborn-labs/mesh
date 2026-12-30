// SPDX-License-Identifier: AGPL-3.0-or-later
use crate::bridge::{self, Command, Event};
use eframe::egui;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[derive(Clone)]
struct Transfer {
    label: String,
    progress: f32,
    detail: String,
}

pub struct FreebornApp {
    commands: mpsc::UnboundedSender<Command>,
    events: mpsc::UnboundedReceiver<Event>,
    pairing_code: String,
    node_id: String,
    paste_code: String,
    peer_name: String,
    message: String,
    status: String,
    refused: Option<String>,
    transfers: Vec<Transfer>,
    texture: Option<egui::TextureHandle>,
    last_qr: String,
    last_event: Instant,
}

impl FreebornApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (commands, mut events) = bridge::start();
        let (ui_events_tx, ui_events_rx) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            while let Some(event) = events.blocking_recv() {
                if ui_events_tx.send(event).is_err() {
                    break;
                }
            }
        });
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        Self {
            commands,
            events: ui_events_rx,
            pairing_code: String::new(),
            node_id: String::new(),
            paste_code: String::new(),
            peer_name: String::new(),
            message: String::new(),
            status: "Starting local mesh…".into(),
            refused: None,
            transfers: Vec::new(),
            texture: None,
            last_qr: String::new(),
            last_event: Instant::now(),
        }
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.try_recv() {
            self.last_event = Instant::now();
            match event {
                Event::Started { code, node_id } => {
                    self.pairing_code = code;
                    self.node_id = node_id;
                    self.status = "Ready to pair directly over your local network".into();
                }
                Event::Paired { peer, route } => {
                    self.peer_name = peer;
                    self.refused = None;
                    self.status = format!("X25519MLKEM768 · {route}");
                }
                Event::Refused(reason) => {
                    self.refused =
                        Some("Peer doesn't support ML-KEM-768. Connection refused.".into());
                    self.status = reason;
                }
                Event::Text { incoming, message } => {
                    self.transfers.push(Transfer {
                        label: if incoming {
                            "Received text"
                        } else {
                            "Sent text"
                        }
                        .into(),
                        progress: 1.0,
                        detail: message,
                    });
                }
                Event::Progress {
                    name,
                    received,
                    total,
                    incoming,
                } => {
                    let percent = if total == 0 {
                        1.0
                    } else {
                        received as f32 / total as f32
                    };
                    let direction = if incoming { "Receiving" } else { "Sending" };
                    let detail = format!("{:.0}%", percent * 100.0);
                    if let Some(row) = self
                        .transfers
                        .iter_mut()
                        .find(|row| row.label == format!("{direction} {name}"))
                    {
                        row.progress = percent;
                        row.detail = detail;
                    } else {
                        self.transfers.push(Transfer {
                            label: format!("{direction} {name}"),
                            progress: percent,
                            detail,
                        });
                    }
                }
                Event::FileDone {
                    name,
                    path,
                    hash,
                    incoming,
                } => {
                    let action = if incoming { "Saved" } else { "Sent" };
                    self.transfers.push(Transfer {
                        label: format!("{action} {name}"),
                        progress: 1.0,
                        detail: format!("{} · SHA-256 {hash}", path.display()),
                    });
                }
                Event::Error(error) => self.status = error,
            }
            ctx.request_repaint();
        }
    }

    fn refresh_qr(&mut self, ctx: &egui::Context) {
        if self.pairing_code.is_empty() || self.last_qr == self.pairing_code {
            return;
        }
        if let Ok(code) = qrcode::QrCode::new(self.pairing_code.as_bytes()) {
            let width = code.width();
            let pixels = code
                .into_colors()
                .into_iter()
                .map(|color| {
                    if color == qrcode::Color::Dark {
                        egui::Color32::BLACK
                    } else {
                        egui::Color32::WHITE
                    }
                })
                .collect();
            self.texture = Some(ctx.load_texture(
                "pairing-qr",
                egui::ColorImage {
                    size: [width, width],
                    pixels,
                },
                egui::TextureOptions::NEAREST,
            ));
            self.last_qr = self.pairing_code.clone();
        }
    }
}

impl eframe::App for FreebornApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_events(ctx);
        self.refresh_qr(ctx);
        if self.last_event.elapsed() > Duration::from_millis(500) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Freeborn");
            ui.label(format!("Node {}", if self.node_id.is_empty() { "starting…" } else { &self.node_id }));
            ui.separator();
            if let Some(message) = &self.refused { ui.colored_label(egui::Color32::RED, message); }
            if !self.peer_name.is_empty() {
                ui.heading(format!("Paired with {}", self.peer_name));
                ui.label(&self.status);
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.message);
                    if ui.button("Send").clicked() && !self.message.trim().is_empty() {
                        let _ = self.commands.send(Command::Text(self.message.clone()));
                        self.message.clear();
                    }
                    if ui.button("Choose file").clicked() {
                        if let Some(path) = rfd::FileDialog::new().pick_file() { let _ = self.commands.send(Command::File(path)); }
                    }
                });
            } else {
                ui.label("Pair directly with another Freeborn window");
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label("Your pairing code");
                        ui.add(egui::TextEdit::multiline(&mut self.pairing_code).desired_width(360.0).desired_rows(2));
                        if let Some(texture) = &self.texture { ui.image((texture.id(), egui::vec2(180.0, 180.0))); }
                    });
                    ui.vertical(|ui| {
                        ui.label("Paste a peer pairing code");
                        ui.add(egui::TextEdit::multiline(&mut self.paste_code).desired_width(360.0).desired_rows(2));
                        if ui.button("Pair").clicked() { let _ = self.commands.send(Command::Pair(self.paste_code.clone())); }
                    });
                });
                ui.label(&self.status);
            }
            ui.separator();
            ui.heading("Transfers");
            egui::ScrollArea::vertical().show(ui, |ui| {
                for row in &self.transfers {
                    ui.label(&row.label);
                    ui.add(egui::ProgressBar::new(row.progress).text(&row.detail));
                }
            });
            ui.label("This build is direct-only. Both peers must be reachable by IP and port. The handshake is restricted to X25519MLKEM768; iroh does not expose the negotiated group through its public API.");
        });
    }
}
