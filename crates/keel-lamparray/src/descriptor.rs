use anyhow::{Result, bail};

const USAGE_PAGE_LIGHTING: u32 = 0x59;
const USAGE_ATTRIBUTES_REPORT: u32 = 0x02;
const USAGE_MULTI_UPDATE_REPORT: u32 = 0x50;
const USAGE_RANGE_UPDATE_REPORT: u32 = 0x60;
const USAGE_CONTROL_REPORT: u32 = 0x70;

/// Report IDs discovered dynamically from a HID Lighting & Illumination (Usage Page 0x59)
/// report descriptor. Works with any LampArray device regardless of its Report ID numbering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LampArrayReportIds {
    pub attributes: u8,
    pub multi_update: u8,
    pub range_update: Option<u8>,
    pub control: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReportScope {
    Empty,
    ReportIdSeen(u8),
    UsagePending(u32),
}

impl LampArrayReportIds {
    pub fn parse_hid_descriptor(desc: &[u8]) -> Result<Self> {
        let mut usage_page: u32 = 0;
        let mut scope = ReportScope::Empty;

        let mut attributes: Option<u8> = None;
        let mut multi_update: Option<u8> = None;
        let mut range_update: Option<u8> = None;
        let mut control: Option<u8> = None;

        let mut assign = |usage: u32, rid: u8| match usage {
            USAGE_ATTRIBUTES_REPORT => {
                attributes.get_or_insert(rid);
            }
            USAGE_MULTI_UPDATE_REPORT => {
                multi_update.get_or_insert(rid);
            }
            USAGE_RANGE_UPDATE_REPORT => {
                range_update.get_or_insert(rid);
            }
            USAGE_CONTROL_REPORT => {
                control.get_or_insert(rid);
            }
            _ => {}
        };

        let mut i = 0;
        while i < desc.len() {
            let prefix = desc[i];
            if prefix == 0xfe {
                // Long item: [0xFE, data_size, long_item_tag, data...]
                if i + 2 >= desc.len() {
                    break;
                }
                let len = desc[i + 1] as usize;
                i += 3 + len;
                continue;
            }

            let size = match prefix & 0x03 {
                0 => 0,
                1 => 1,
                2 => 2,
                _ => 4,
            };
            if i + 1 + size > desc.len() {
                break;
            }
            let val = match size {
                0 => 0u32,
                1 => u32::from(desc[i + 1]),
                2 => u32::from(u16::from_le_bytes([desc[i + 1], desc[i + 2]])),
                4 => u32::from_le_bytes([desc[i + 1], desc[i + 2], desc[i + 3], desc[i + 4]]),
                _ => unreachable!(),
            };

            let tag_and_type = prefix & 0xfc;
            match tag_and_type {
                0x04 => usage_page = val, // Global: Usage Page
                0x84 => {
                    // Global: Report ID
                    if let Ok(id) = u8::try_from(val) {
                        if let ReportScope::UsagePending(usage) = scope {
                            assign(usage, id);
                        }
                        scope = ReportScope::ReportIdSeen(id);
                    }
                }
                0x08 if usage_page == USAGE_PAGE_LIGHTING => {
                    // Local: Usage (supports Report ID appearing either before or after Usage)
                    match scope {
                        ReportScope::ReportIdSeen(rid) => assign(val, rid),
                        ReportScope::Empty | ReportScope::UsagePending(_)
                            if matches!(
                                val,
                                USAGE_ATTRIBUTES_REPORT
                                    | USAGE_MULTI_UPDATE_REPORT
                                    | USAGE_RANGE_UPDATE_REPORT
                                    | USAGE_CONTROL_REPORT
                            ) =>
                        {
                            scope = ReportScope::UsagePending(val);
                        }
                        ReportScope::Empty | ReportScope::UsagePending(_) => {}
                    }
                }
                0xc0 => {
                    // Main: End Collection — reset logical report scope for next collection.
                    scope = ReportScope::Empty;
                }
                _ => {}
            }

            i += 1 + size;
        }

        let Some(attributes) = attributes else {
            bail!("HID descriptor missing LampArrayAttributesReport (usage 0x59:0x02)");
        };
        let Some(multi_update) = multi_update else {
            bail!("HID descriptor missing LampMultiUpdateReport (usage 0x59:0x50)");
        };
        let Some(control) = control else {
            bail!("HID descriptor missing LampArrayControlReport (usage 0x59:0x70)");
        };

        Ok(Self {
            attributes,
            multi_update,
            range_update,
            control,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_galleon_dial_lamparray_descriptor() {
        // Real descriptor read from Corsair Galleon 100 SD (1b1c:2b18, interface 3).
        let hex = "05590901a10185e00902a1020903150027ffff000095017510b10309040905090609070908\
                   27ffffff7f95057520b103c085e10920a102092127ffff000095017510b102c085e20922a102\
                   0921b1020923092409250927092627ffffff7f95057520b10209280929092a092b092c092d\
                   26ff0095067508b102c085e30950a102090325089501b10209552501b102092127ffff0000\
                   95087510b1020951095209530954095109520953095409510952095309540951095209530954\
                   095109520953095409510952095309540951095209530954095109520953095426ff0095207508\
                   b102c085e40960a102095525019501b1020961096227ffff000095027510b1020951095209530954\
                   26ff0095047508b102c085e50970a102097125019501b102c0c0";
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();

        let ids = LampArrayReportIds::parse_hid_descriptor(&bytes).unwrap();
        assert_eq!(ids.attributes, 0xe0);
        assert_eq!(ids.multi_update, 0xe3);
        assert_eq!(ids.range_update, Some(0xe4));
        assert_eq!(ids.control, 0xe5);
    }
}
