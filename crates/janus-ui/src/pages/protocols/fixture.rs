//! Debug-only end-to-end fixture: one ephemeral loopback TCP session.
//! Do not share this path with startup or attach it to real devices.
use super::*;
use crate::WorkspaceProbe;

fn notify_frame(function: u8, frame: u8) -> [u8; 19] {
    let mut packet = [
        0xaa, 0x11, 0x0b, 14, function, 0, 0, 0, 0, 1, 0, 6, frame, 0, 1, 2, frame, 0, 0,
    ];
    let mut crc = 0xffu8;
    for byte in &packet[..18] {
        crc ^= byte;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc & 0x80 == 0 { 0 } else { 7 };
        }
    }
    packet[18] = crc;
    packet
}

impl JanusApp {
    /// Drives only our explicit LocalEcho tab, never a saved profile.
    /// Returns false if navigation changes during startup or the token is retired.
    pub(crate) fn workspace_probe_tick(
        &mut self,
        probe: &mut WorkspaceProbe,
        cx: &mut Context<Self>,
    ) -> bool {
        if !probe.started {
            self.goto(Route::Tcp);
            self.connect_network(Route::Tcp, true, cx);
            probe.started = true;
            cx.notify();
            return true;
        }
        if probe.binding.is_none() {
            if self.route != Route::Tcp {
                return false;
            }
            let Some(id) = self.devices_ui.active_tab("tcp") else {
                return true;
            };
            if !self
                .devices_ui
                .mock
                .sessions
                .get(&id)
                .and_then(|session| session.network.as_ref())
                .is_some_and(|link| link.label == "Local fixture")
            {
                return false;
            }
            let Ok(current) = self.service.stream_binding(id) else {
                return true;
            };
            let b = self
                .service
                .bind_protocol_config(
                    current,
                    janus_services::ProtocolConfig {
                        id: "gh-uprotocol".to_owned(),
                        version: 1,
                        line: None,
                    },
                )
                .expect("fixture GH3220 binding");
            probe.binding = Some(b);
            self.goto(Route::Protocols);
            cx.notify();
        }
        let binding = probe.binding.expect("fixture binding");
        if !self.binding_open(binding) {
            return false;
        }
        if !probe.reported
            && self
                .service
                .protocol_summary(binding)
                .is_ok_and(|summary| summary.records >= 2)
        {
            probe.reported = true;
            eprintln!("JANUS_PROTOCOL_WORKSPACE_FIXTURE_READY");
        }
        for (function, frame) in [(0, probe.frame), (1, probe.frame.wrapping_add(50))] {
            if self
                .service
                .send(binding.device_id, &notify_frame(function, frame))
                .is_err()
            {
                return false;
            }
        }
        probe.frame = probe.frame.wrapping_add(1);
        true
    }
}
