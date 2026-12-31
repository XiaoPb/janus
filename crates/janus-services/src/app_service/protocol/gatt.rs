//! Route-aware, passive Bluetooth SIG decode. The legacy GattPacket
//! projection continues to feed raw terminal consumers but never this decoder.
use super::*;
use janus_protocols::ble_gatt::{self, GattValue};

impl PlainStream {
    pub(in crate::app_service) fn receive_standard_gatt(&mut self, packet: &crate::Packet) {
        let crate::Route::Gatt {
            service,
            characteristic,
        } = packet.route
        else {
            return;
        };
        if self.protocol.id != "ble-gatt"
            || packet.boundary != crate::Boundary::Notification
            || packet.direction != Direction::Rx
            || packet.timestamp < self.boundary
        {
            return;
        }
        let at = packet
            .timestamp
            .saturating_duration_since(self.started)
            .as_millis() as u64;
        self.history.observed(at);
        let Some(info) = ble_gatt::characteristic_info(service, characteristic) else {
            self.history.stats.unknown = self.history.stats.unknown.saturating_add(1);
            return;
        };
        let route = format!(
            "ble/gatt/{:04x}/{:04x}/rx",
            info.service, info.characteristic
        );
        let record = ble_gatt::decode(service, characteristic, &packet.payload);
        let mut fields = vec![];
        let mut text = vec![];
        match record {
            Ok(Some(record)) => {
                for field in record.fields {
                    let name = field.name;
                    if let Some(unit) = field.unit
                        && self.history.gatt_units.len() < 1024
                    {
                        self.history.gatt_units.entry(name.clone()).or_insert(unit);
                    }
                    match field.value {
                        GattValue::Unsigned(v) => fields.push((name, v as f64)),
                        GattValue::Signed(v) => fields.push((name, v as f64)),
                        GattValue::Number(v) if v.is_finite() => fields.push((name, v)),
                        GattValue::Bool(v) => fields.push((name, if v { 1.0 } else { 0.0 })),
                        GattValue::Text(v) => text.push((name, v)),
                        // Explicit status text, but no numeric placeholder.
                        GattValue::Unavailable(v) => {
                            text.push((format!("{name}.status"), format!("{v:?}")))
                        }
                        GattValue::Number(_) => {}
                    }
                }
            }
            Ok(None) => return,
            Err(error) => {
                self.history.error();
                text.push((
                    format!(
                        "gatt.{:04x}.{:04x}.decode_error",
                        info.service, info.characteristic
                    ),
                    error.to_string(),
                ));
            }
        }
        // Keep field identity in long-format CSV; status values are text and do not
        // silently replace a numeric reading with zero.
        if let Some(sink) = &mut self.history.csv
            && packet.timestamp >= sink.since
        {
            for (name, value) in &fields {
                sink.offer_numbers(at, name, *value);
            }
            for (name, value) in &text {
                sink.offer_text(at, name, value);
            }
        }
        self.history.record(&route, at, fields, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard::{self, Group};
    fn packet(at: Instant, s: u16, c: u16, bytes: &[u8]) -> crate::Packet {
        crate::Packet {
            timestamp: at,
            direction: Direction::Rx,
            route: crate::Route::Gatt {
                service: ble_gatt::uuid16(s),
                characteristic: ble_gatt::uuid16(c),
            },
            boundary: crate::Boundary::Notification,
            payload: Arc::from(bytes),
            retain: false,
            mqtt_qos: None,
        }
    }
    #[test]
    fn standard_gatt_exact_values_do_not_stitch_or_mix_groups() {
        let now = Instant::now();
        let mut stream = PlainStream::new("ble", now);
        stream.protocol = &binding::BLE_GATT;
        stream.receive_standard_gatt(&packet(now, 0x180f, 0x2a19, &[90]));
        stream.receive_standard_gatt(&packet(now, 0x180d, 0x2a37, &[0, 72]));
        stream.receive_standard_gatt(&packet(now, 0x180d, 0x2a37, &[0])); // malformed, not a fragment
        stream.receive_standard_gatt(&packet(now, 0x180d, 0x2a37, &[0, 75]));
        stream.receive_standard_gatt(&packet(now, 0x180a, 0x2a29, b"Sensor"));
        stream.receive_standard_gatt(&packet(now, 0x180a, 0x2a19, &[99])); // exact pair unknown
        let mut rejected = packet(now, 0x180f, 0x2a19, &[81]);
        rejected.direction = Direction::Tx;
        stream.receive_standard_gatt(&rejected);
        rejected.direction = Direction::Rx;
        rejected.boundary = crate::Boundary::Stream;
        stream.receive_standard_gatt(&rejected);
        assert_eq!(stream.history.stats.records, 5);
        assert_eq!(stream.history.stats.errors, 1);
        assert_eq!(stream.history.stats.unknown, 1);
        let rows = &stream.history.rows;
        assert_eq!(
            dashboard::group(&rows[0]),
            Group::Gatt {
                service: 0x180f,
                characteristic: 0x2a19
            }
        );
        assert_eq!(
            dashboard::group(&rows[1]),
            Group::Gatt {
                service: 0x180d,
                characteristic: 0x2a37
            }
        );
        assert_eq!(rows[0].fields[0].1, 90.0);
        assert_eq!(rows[1].fields[0].1, 72.0);
        assert!(rows[2].fields.is_empty());
        assert_eq!(rows[3].fields[0].1, 75.0);
        assert_eq!(rows[4].text[0].1, "Sensor");
        assert_eq!(
            stream.history.gatt_units.get(&rows[1].fields[0].0).copied(),
            Some("bpm")
        );
    }
}
