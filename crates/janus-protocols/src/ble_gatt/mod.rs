//! Stateless decoder for complete Bluetooth SIG GATT characteristic values.
//! No stream framing, connection control, scanning, reads or writes occur here.
//! See Bluetooth SIG Assigned Numbers, GSS and individual service specifications.
//! Unassigned/vendor UUIDs are never matched by their low bits.
mod ext;
#[cfg(test)]
mod ext_tests;
mod medfloat;
mod services;
#[cfg(test)]
mod tests;

pub use medfloat::MedFloatSpecial;

#[derive(Debug, Clone, PartialEq)]
pub enum GattValue {
    Unsigned(u64),
    Signed(i64),
    Number(f64),
    Bool(bool),
    Text(String),
    Unavailable(MedFloatSpecial),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GattField {
    pub name: String,
    pub value: GattValue,
    pub unit: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GattRecord {
    pub service: u16,
    pub characteristic: u16,
    pub fields: Vec<GattField>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GattError {
    TooLong,
    Truncated,
    TrailingBytes,
    InvalidValue,
    InvalidUtf8,
}
impl std::fmt::Display for GattError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLong => "Characteristic value exceeds ATT limit",
            Self::Truncated => "Incomplete characteristic value",
            Self::TrailingBytes => "Unexpected characteristic bytes",
            Self::InvalidValue => "Invalid characteristic value",
            Self::InvalidUtf8 => "Invalid characteristic UTF-8",
        })
    }
}
impl std::error::Error for GattError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharacteristicInfo {
    pub service: u16,
    pub characteristic: u16,
    pub service_name: &'static str,
    pub characteristic_name: &'static str,
}
macro_rules! characteristics {
    ($(($s:literal,$c:literal,$sn:literal,$cn:literal)),* $(,)?) => {
        pub const CHARACTERISTICS: &[CharacteristicInfo] = &[
            $(CharacteristicInfo{service:$s, characteristic:$c, service_name:$sn, characteristic_name:$cn}),*
        ];
    };
}
characteristics! {
    (0x180f,0x2a19,"Battery","Battery Level"),
    (0x180d,0x2a37,"Heart Rate","Heart Rate Measurement"),
    (0x180d,0x2a38,"Heart Rate","Body Sensor Location"),
    (0x180a,0x2a23,"Device Information","System ID"),
    (0x180a,0x2a24,"Device Information","Model Number"),
    (0x180a,0x2a25,"Device Information","Serial Number"),
    (0x180a,0x2a26,"Device Information","Firmware Revision"),
    (0x180a,0x2a27,"Device Information","Hardware Revision"),
    (0x180a,0x2a28,"Device Information","Software Revision"),
    (0x180a,0x2a29,"Device Information","Manufacturer Name"),
    (0x180a,0x2a50,"Device Information","PnP ID"),
    (0x1809,0x2a1c,"Health Thermometer","Temperature Measurement"),
    (0x1809,0x2a1d,"Health Thermometer","Temperature Type"),
    (0x1809,0x2a1e,"Health Thermometer","Intermediate Temperature"),
    (0x1809,0x2a21,"Health Thermometer","Measurement Interval"),
    (0x1822,0x2a5e,"Pulse Oximeter","Spot-check Measurement"),
    (0x1822,0x2a5f,"Pulse Oximeter","Continuous Measurement"),
    (0x1810,0x2a35,"Blood Pressure","Blood Pressure Measurement"),
    (0x1810,0x2a36,"Blood Pressure","Intermediate Cuff Pressure"),
    (0x1810,0x2a49,"Blood Pressure","Blood Pressure Feature"),
    (0x181a,0x2a6d,"Environmental Sensing","Pressure"),
    (0x181a,0x2a6e,"Environmental Sensing","Temperature"),
    (0x181a,0x2a6f,"Environmental Sensing","Humidity"),
    (0x181d,0x2a9d,"Weight Scale","Weight Measurement"),
    (0x181d,0x2a9e,"Weight Scale","Weight Scale Feature"),
    (0x1814,0x2a53,"Running Speed and Cadence","RSC Measurement"),
    (0x1814,0x2a54,"Running Speed and Cadence","RSC Feature"),
    (0x1816,0x2a5b,"Cycling Speed and Cadence","CSC Measurement"),
    (0x1816,0x2a5c,"Cycling Speed and Cadence","CSC Feature"),
    (0x1805,0x2a2b,"Current Time","Current Time"),
    (0x1808,0x2a18,"Glucose","Glucose Measurement"),
    (0x1808,0x2a34,"Glucose","Glucose Measurement Context"),
    (0x1808,0x2a51,"Glucose","Glucose Feature"),
    (0x1822,0x2a60,"Pulse Oximeter","PLX Features"),
}

pub const fn uuid16(short: u16) -> u128 {
    ((short as u128) << 96) | 0x00000000_0000_1000_8000_00805f9b34fb
}
fn short_uuid(uuid: u128) -> Option<u16> {
    let short = (uuid >> 96) as u16;
    (uuid16(short) == uuid).then_some(short)
}
pub fn characteristic_info(
    service: u128,
    characteristic: u128,
) -> Option<&'static CharacteristicInfo> {
    let (service, characteristic) = (short_uuid(service)?, short_uuid(characteristic)?);
    CHARACTERISTICS
        .iter()
        .find(|entry| entry.service == service && entry.characteristic == characteristic)
}

/// Unknown complete service/characteristic pair returns None (raw transport unchanged).
/// A recognized malformed payload never emits any partial fields.
pub fn decode(
    service: u128,
    characteristic: u128,
    value: &[u8],
) -> Result<Option<GattRecord>, GattError> {
    let Some(info) = characteristic_info(service, characteristic) else {
        return Ok(None);
    };
    if value.len() > 512 {
        return Err(GattError::TooLong);
    }
    let mut record = GattRecord {
        service: info.service,
        characteristic: info.characteristic,
        fields: Vec::new(),
    };
    services::decode(&mut record, value)?;
    Ok(Some(record))
}
impl GattRecord {
    fn add(&mut self, name: &str, value: GattValue, unit: Option<&'static str>) {
        self.fields.push(GattField {
            name: format!(
                "gatt.{:04x}.{:04x}.{name}",
                self.service, self.characteristic
            ),
            value,
            unit,
        });
    }
    fn uint(&mut self, name: &str, v: impl Into<u64>, unit: Option<&'static str>) {
        self.add(name, GattValue::Unsigned(v.into()), unit);
    }
    fn number(&mut self, name: &str, v: f64, unit: Option<&'static str>) {
        self.add(name, GattValue::Number(v), unit);
    }
    fn boolean(&mut self, name: &str, v: bool) {
        self.add(name, GattValue::Bool(v), None);
    }
    fn medical(&mut self, name: &str, v: GattValue, unit: &'static str) {
        self.add(name, v, Some(unit));
    }
}

struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], GattError> {
        let (head, tail) = self.0.split_at_checked(N).ok_or(GattError::Truncated)?;
        self.0 = tail;
        Ok(head.try_into().expect("fixed checked length"))
    }
    fn u8(&mut self) -> Result<u8, GattError> {
        Ok(self.take::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, GattError> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    fn u24(&mut self) -> Result<u32, GattError> {
        let [a, b, c] = self.take()?;
        Ok(u32::from_le_bytes([a, b, c, 0]))
    }
    fn u32(&mut self) -> Result<u32, GattError> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    fn sf(&mut self) -> Result<GattValue, GattError> {
        Ok(medfloat::sfloat(self.u16()?))
    }
    fn float(&mut self) -> Result<GattValue, GattError> {
        Ok(medfloat::float(self.u32()?))
    }
    fn date_time(&mut self) -> Result<String, GattError> {
        let y = self.u16()?;
        let [m, d, h, min, s] = self.take()?;
        if (y != 0 && !(1582..=9999).contains(&y))
            || m > 12
            || d > 31
            || h > 23
            || min > 59
            || s > 59
        {
            return Err(GattError::InvalidValue);
        }
        // Keep the device-provided calendar fields, with zero meaning unknown.
        // This is not a UTC instant, and no host time is substituted.
        Ok(format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}"))
    }
    fn finish(self) -> Result<(), GattError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(GattError::TrailingBytes)
        }
    }
}
