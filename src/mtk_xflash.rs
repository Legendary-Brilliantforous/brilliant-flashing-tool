#![allow(dead_code)]
//! XFlash protocol implementation for MediaTek devices.
//!
//! This is the *second* (newer) DA protocol used by mtkclient, layered on top
//! of a live first-stage DA. It uses a 0xFEEEEEEF magic-framed packet scheme
//! with device-control commands, storage detection and packet checksums, and
//! is what enables raw offset read/write on devices with a corrupt GPT.
//!
//! Protocol reference: mtkclient/Library/DA/xflash/xflash_param.py (Cmd) and
//! xflash_lib.py (DAXFlash). Every command number here is taken verbatim from
//! that source so the two stay in lock-step.
//!
//! Status: foundation (framing + Cmd table + storage info structs). Read/write/
//! format land in subsequent pieces.

use crate::mtk::BromSession;
use std::time::Duration;

/// XFlash packet magic.
pub const MAGIC: u32 = 0xFEEEEEEF;
/// Sync signal returned after a successful stage-2 jump.
pub const SYNC_SIGNAL: u32 = 0x434E5953;

/// Command table (verbatim from xflash_param.py::Cmd).
#[allow(dead_code)]
pub mod cmd {
    pub const UNKNOWN: u32 = 0x010000;
    pub const DOWNLOAD: u32 = 0x010001;
    pub const UPLOAD: u32 = 0x010002;
    pub const FORMAT: u32 = 0x010003;
    pub const WRITE_DATA: u32 = 0x010004;
    pub const READ_DATA: u32 = 0x010005;
    pub const FORMAT_PARTITION: u32 = 0x010006;
    pub const SHUTDOWN: u32 = 0x010007;
    pub const BOOT_TO: u32 = 0x010008;
    pub const DEVICE_CTRL: u32 = 0x010009;
    pub const INIT_EXT_RAM: u32 = 0x01000A;
    pub const SWITCH_USB_SPEED: u32 = 0x01000B;
    pub const READ_OTP_ZONE: u32 = 0x01000C;
    pub const WRITE_OTP_ZONE: u32 = 0x01000D;
    pub const WRITE_EFUSE: u32 = 0x01000E;
    pub const READ_EFUSE: u32 = 0x01000F;
    pub const NAND_BMT_REMARK: u32 = 0x010010;
    pub const SETUP_ENVIRONMENT: u32 = 0x010100;
    pub const SETUP_HW_INIT_PARAMS: u32 = 0x010101;

    pub const SET_BMT_PERCENTAGE: u32 = 0x020001;
    pub const SET_BATTERY_OPT: u32 = 0x020002;
    pub const SET_CHECKSUM_LEVEL: u32 = 0x020003;
    pub const SET_RESET_KEY: u32 = 0x020004;
    pub const SET_HOST_INFO: u32 = 0x020005;
    pub const SET_META_BOOT_MODE: u32 = 0x020006;
    pub const SET_EMMC_HWRESET_PIN: u32 = 0x020007;
    pub const SET_GENERATE_GPX: u32 = 0x020008;
    pub const SET_REGISTER_VALUE: u32 = 0x020009;
    pub const SET_EXTERNAL_SIG: u32 = 0x02000A;
    pub const SET_REMOTE_SEC_POLICY: u32 = 0x02000B;
    pub const SET_ALL_IN_ONE_SIG: u32 = 0x02000C;
    pub const SET_RSC_INFO: u32 = 0x02000D;
    pub const SET_UPDATE_FW: u32 = 0x020010;
    pub const SET_UFS_CONFIG: u32 = 0x020011;

    pub const GET_EMMC_INFO: u32 = 0x040001;
    pub const GET_NAND_INFO: u32 = 0x040002;
    pub const GET_NOR_INFO: u32 = 0x040003;
    pub const GET_UFS_INFO: u32 = 0x040004;
    pub const GET_DA_VERSION: u32 = 0x040005;
    pub const GET_EXPIRE_DATA: u32 = 0x040006;
    pub const GET_PACKET_LENGTH: u32 = 0x040007;
    pub const GET_RANDOM_ID: u32 = 0x040008;
    pub const GET_PARTITION_TBL_CATA: u32 = 0x040009;
    pub const GET_CONNECTION_AGENT: u32 = 0x04000A;
    pub const GET_USB_SPEED: u32 = 0x04000B;
    pub const GET_RAM_INFO: u32 = 0x04000C;
    pub const GET_CHIP_ID: u32 = 0x04000D;
    pub const GET_OTP_LOCK_STATUS: u32 = 0x04000E;
    pub const GET_BATTERY_VOLTAGE: u32 = 0x04000F;
    pub const GET_RPMB_STATUS: u32 = 0x040010;
    pub const GET_EXPIRE_DATE: u32 = 0x040011;
    pub const GET_DRAM_TYPE: u32 = 0x040012;
    pub const GET_DEV_FW_INFO: u32 = 0x040013;
    pub const GET_HRID: u32 = 0x040014;
    pub const GET_ERROR_DETAIL: u32 = 0x040015;
    pub const SLA_ENABLED_STATUS: u32 = 0x040016;

    pub const START_DL_INFO: u32 = 0x080001;
    pub const END_DL_INFO: u32 = 0x080002;
    pub const ACT_LOCK_OTP_ZONE: u32 = 0x080003;
    pub const DISABLE_EMMC_HWRESET_PIN: u32 = 0x080004;
    pub const CC_OPTIONAL_DOWNLOAD_ACT: u32 = 0x080005;
    pub const DA_STOR_LIFE_CYCLE_CHECK: u32 = 0x080007;

    pub const UNKNOWN_CTRL_CODE: u32 = 0x0E0000;
    pub const CTRL_STORAGE_TEST: u32 = 0x0E0001;
    pub const CTRL_RAM_TEST: u32 = 0x0E0002;
    pub const DEVICE_CTRL_READ_REGISTER: u32 = 0x0E0003;
}

/// XFlash storage info structs (mirroring mtkclient/Library/DA/storage.py).
#[derive(Debug, Clone, Default)]
pub struct EmmcInfo {
    pub storage_type: u32,
    pub block_size: u32,
    pub boot1_size: u64,
    pub boot2_size: u64,
    pub rpmb_size: u64,
    pub gp1_size: u64,
    pub gp2_size: u64,
    pub gp3_size: u64,
    pub gp4_size: u64,
    pub user_size: u64,
    pub cid: Vec<u8>,
    pub fwver: u64,
}

#[derive(Debug, Clone, Default)]
pub struct UfsInfo {
    pub storage_type: u32,
    pub block_size: u32,
    pub lu0_size: u64,
    pub lu1_size: u64,
    pub lu2_size: u64,
    pub cid: Vec<u8>,
    pub fwver: Vec<u8>,
    pub serial: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct NandInfo {
    pub storage_type: u32,
    pub page_size: u32,
    pub block_size: u32,
    pub spare_size: u32,
    pub total_size: u64,
    pub available_size: u64,
    pub nand_id: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct NorInfo {
    pub storage_type: u32,
    pub page_size: u32,
    pub available_size: u64,
}

#[derive(Debug, Clone, Default)]
pub struct RamInfo {
    pub ram_type: u32,
    pub base_address: u64,
    pub size: u64,
}

#[derive(Debug, Clone, Default)]
pub struct DaStorage {
    pub flashtype: String, // "emmc" | "nand" | "nor" | "ufs"
    pub emmc: Option<EmmcInfo>,
    pub ufs: Option<UfsInfo>,
    pub nand: Option<NandInfo>,
    pub nor: Option<NorInfo>,
    pub sram: Option<RamInfo>,
    pub dram: Option<RamInfo>,
    pub pagesize: u32,
}

/// Parse an EMMC info payload (per mtkclient get_emmc_info).
pub fn parse_emmc_info(data: &[u8]) -> Option<EmmcInfo> {
    if data.len() < 8 + 8 * 8 + 4 * 4 + 8 {
        return None;
    }
    let mut pos = 0usize;
    let storage_type = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
    pos += 4;
    let block_size = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
    pos += 4;
    let q = |p: &mut usize| -> u64 {
        let v = u64::from_le_bytes(data[*p..*p + 8].try_into().unwrap());
        *p += 8;
        v
    };
    let boot1_size = q(&mut pos);
    let boot2_size = q(&mut pos);
    let rpmb_size = q(&mut pos);
    let gp1_size = q(&mut pos);
    let gp2_size = q(&mut pos);
    let gp3_size = q(&mut pos);
    let gp4_size = q(&mut pos);
    let user_size = q(&mut pos);
    let cid = data[pos..pos + 4 * 4].to_vec();
    pos += 4 * 4;
    let fwver = u64::from_le_bytes(data[pos..pos + 8].try_into().unwrap());
    Some(EmmcInfo {
        storage_type,
        block_size,
        boot1_size,
        boot2_size,
        rpmb_size,
        gp1_size,
        gp2_size,
        gp3_size,
        gp4_size,
        user_size,
        cid,
        fwver,
    })
}

/// Parse a UFS info payload (per mtkclient get_ufs_info).
pub fn parse_ufs_info(data: &[u8]) -> Option<UfsInfo> {
    let hdr = (2 * 4) + (3 * 8);
    if data.len() < hdr {
        return None;
    }
    let storage_type = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let block_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let lu2_size = u64::from_le_bytes(data[8..16].try_into().unwrap());
    let lu1_size = u64::from_le_bytes(data[16..24].try_into().unwrap());
    let lu0_size = u64::from_le_bytes(data[24..32].try_into().unwrap());
    let buf = &data[hdr..];
    let cid = if buf.len() >= 16 { buf[..16].to_vec() } else { Vec::new() };
    let fwver = if buf.len() >= 22 + 4 { buf[22..26].to_vec() } else { Vec::new() };
    let serial = if buf.len() >= 30 + 0xC { buf[30..30 + 0xC].to_vec() } else { Vec::new() };
    Some(UfsInfo {
        storage_type,
        block_size,
        lu0_size,
        lu1_size,
        lu2_size,
        cid,
        fwver,
        serial,
    })
}

/// Parse a NAND info payload (per mtkclient get_nand_info).
pub fn parse_nand_info(data: &[u8]) -> Option<NandInfo> {
    if data.len() < 16 + 16 + 1 {
        return None;
    }
    let storage_type = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let page_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let block_size = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
    let spare_size = u32::from_le_bytes([data[12], data[13], data[14], data[15]]);
    let total_size = u64::from_le_bytes(data[16..24].try_into().unwrap());
    let available_size = u64::from_le_bytes(data[24..32].try_into().unwrap());
    let nand_id = if data.len() >= 33 + 12 { data[33..45].to_vec() } else { Vec::new() };
    Some(NandInfo {
        storage_type,
        page_size,
        block_size,
        spare_size,
        total_size,
        available_size,
        nand_id,
    })
}

/// Parse a NOR info payload (per mtkclient get_nor_info).
pub fn parse_nor_info(data: &[u8]) -> Option<NorInfo> {
    if data.len() < 16 {
        return None;
    }
    let storage_type = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let page_size = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    let available_size = u64::from_le_bytes(data[8..16].try_into().unwrap());
    Some(NorInfo {
        storage_type,
        page_size,
        available_size,
    })
}

/// Parse a RAM info payload (per mtkclient get_ram_info): 24 bytes (32-bit)
/// or 48 bytes (64-bit).
pub fn parse_ram_info(data: &[u8]) -> Option<(RamInfo, RamInfo)> {
    let mut sram = RamInfo::default();
    let mut dram = RamInfo::default();
    if data.len() == 24 {
        sram.ram_type = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        sram.base_address = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as u64;
        sram.size = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as u64;
        dram.ram_type = u32::from_le_bytes([data[12], data[13], data[14], data[15]]);
        dram.base_address = u32::from_le_bytes([data[16], data[17], data[18], data[19]]) as u64;
        dram.size = u32::from_le_bytes([data[20], data[21], data[22], data[23]]) as u64;
        Some((sram, dram))
    } else if data.len() == 48 {
        sram.ram_type = u64::from_le_bytes(data[0..8].try_into().unwrap()) as u32;
        sram.base_address = u64::from_le_bytes(data[8..16].try_into().unwrap());
        sram.size = u64::from_le_bytes(data[16..24].try_into().unwrap());
        dram.ram_type = u64::from_le_bytes(data[24..32].try_into().unwrap()) as u32;
        dram.base_address = u64::from_le_bytes(data[32..40].try_into().unwrap());
        dram.size = u64::from_le_bytes(data[40..48].try_into().unwrap());
        Some((sram, dram))
    } else {
        None
    }
}

/// XFlash session: wraps a BromSession and implements the 0xFEEEEEEF-framed
/// device-control protocol. Storage info is populated by `reinit`.
pub struct XFlashSession {
    session: BromSession,
    pub storage: DaStorage,
    pub read_packet_length: usize,
    pub write_packet_length: usize,
    pub chip_id: Option<u16>,
    pub da_version: Option<Vec<u8>>,
    pub random_id: Option<Vec<u8>>,
}

impl XFlashSession {
    pub fn new(session: BromSession) -> Self {
        Self {
            session,
            storage: DaStorage::default(),
            read_packet_length: 0x100000,
            write_packet_length: 0x100000,
            chip_id: None,
            da_version: None,
            random_id: None,
        }
    }

    /// Write a 12-byte xflash header (MAGIC, datatype, length) then data.
    pub fn xsend(&self, data: &[u8], datatype: u32) -> bool {
        let mut hdr = Vec::with_capacity(12);
        hdr.extend_from_slice(&MAGIC.to_le_bytes());
        hdr.extend_from_slice(&datatype.to_le_bytes());
        hdr.extend_from_slice(&(data.len() as u32).to_le_bytes());
        if self.session.write(&hdr).is_err() {
            return false;
        }
        if data.is_empty() {
            return true;
        }
        self.session.write(data).is_ok()
    }

    /// Convenience: xsend an integer as 4 or 8 bytes.
    pub fn xsend_int(&self, value: u64, datatype: u32, is64bit: bool) -> bool {
        let bytes = if is64bit {
            value.to_le_bytes().to_vec()
        } else {
            (value as u32).to_le_bytes().to_vec()
        };
        self.xsend(&bytes, datatype)
    }

    /// Read a 12-byte xflash header + payload. Returns payload bytes.
    pub fn xread(&self) -> Result<Vec<u8>, String> {
        let hdr = self.session.read_exact(12, Duration::from_secs(5))?;
        if hdr.len() < 12 {
            return Err(format!("xread: short header ({} bytes)", hdr.len()));
        }
        let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        if magic != MAGIC {
            return Err(format!("xread: wrong magic 0x{:08x}", magic));
        }
        // hdr[4..8] = datatype (ignored here), hdr[8..12] = length
        let length = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
        if length == 0 {
            return Ok(Vec::new());
        }
        self.session.read_exact(length, Duration::from_secs(30))
    }

    /// Read a 12-byte header + payload and interpret the payload as a status
    /// code. Returns the status (0 = success).
    pub fn status(&self) -> i32 {
        match self.session.read_exact(12, Duration::from_secs(5)) {
            Ok(hdr) if hdr.len() >= 12 => {
                let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                if magic != MAGIC {
                    return -1;
                }
                let length = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
                if length == 0 {
                    return 0;
                }
                match self.session.read_exact(length, Duration::from_secs(5)) {
                    Ok(payload) if payload.len() >= 4 => {
                        i32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]])
                    }
                    _ => -1,
                }
            }
            _ => -1,
        }
    }

    /// Send a device-control command. Returns the response payload (or empty).
    pub fn send_devctrl(&self, cmd: u32, param: Option<&[u8]>) -> Vec<u8> {
        if !self.xsend(&[], cmd::DEVICE_CTRL) {
            return Vec::new();
        }
        let st = self.status();
        if st != 0 {
            return Vec::new();
        }
        if !self.xsend_int(cmd as u64, cmd::DEVICE_CTRL, false) {
            return Vec::new();
        }
        let st = self.status();
        if st != 0 {
            return Vec::new();
        }
        if let Some(p) = param {
            // send_param: chunked write of the param blob
            let mut pkt = Vec::with_capacity(12);
            pkt.extend_from_slice(&MAGIC.to_le_bytes());
            pkt.extend_from_slice(&1u32.to_le_bytes()); // DT_PROTOCOL_FLOW
            pkt.extend_from_slice(&(p.len() as u32).to_le_bytes());
            let _ = self.session.write(&pkt);
            let _ = self.session.write(p);
            let _ = self.status();
        } else {
            // read response
            if let Ok(resp) = self.xread() {
                let _ = self.status();
                return resp;
            }
        }
        Vec::new()
    }

    /// Send CMD_READ_DATA params and return true on success.
    pub fn cmd_read_data(&self, addr: u64, size: u64, storage: u32, parttype: u32) -> bool {
        if !self.xsend(&[], cmd::READ_DATA) {
            return false;
        }
        if self.status() != 0 {
            return false;
        }
        // param: storage u32, parttype u32, addr u64, size u64, + 8 u32 nandext (zeros)
        let mut param = Vec::with_capacity(4 + 4 + 8 + 8 + 8 * 4);
        param.extend_from_slice(&storage.to_le_bytes());
        param.extend_from_slice(&parttype.to_le_bytes());
        param.extend_from_slice(&addr.to_le_bytes());
        param.extend_from_slice(&size.to_le_bytes());
        for _ in 0..8 {
            param.extend_from_slice(&0u32.to_le_bytes());
        }
        // send_param: chunked write of param blob with 12-byte header
        let mut pkt = Vec::with_capacity(12);
        pkt.extend_from_slice(&MAGIC.to_le_bytes());
        pkt.extend_from_slice(&1u32.to_le_bytes()); // DT_PROTOCOL_FLOW
        pkt.extend_from_slice(&(param.len() as u32).to_le_bytes());
        if self.session.write(&pkt).is_err() {
            return false;
        }
        if self.session.write(&param).is_err() {
            return false;
        }
        self.status() == 0
    }

    /// Read `length` bytes from an absolute flash offset using the xflash
    /// READ_DATA protocol (0xFEEEEEEF-framed, chunked, with per-chunk ack).
    /// Defaults to eMMC user partition (storage=1, parttype=8).
    pub fn readflash(&self, addr: u64, length: u64) -> Result<Vec<u8>, String> {
        self.readflash_typed(addr, length, 1, 8)
    }

    pub fn readflash_typed(&self, addr: u64, length: u64, storage: u32, parttype: u32) -> Result<Vec<u8>, String> {
        if length == 0 {
            return Err("readflash length is 0".to_string());
        }
        if !self.cmd_read_data(addr, length, storage, parttype) {
            return Err("cmd_read_data failed".to_string());
        }
        let mut buffer: Vec<u8> = Vec::with_capacity(length as usize);
        let mut bytesread: u64 = 0;
        let mut bytestoread = length;
        while bytestoread > 0 {
            let hdr = self.session.read_exact(12, Duration::from_secs(5))?;
            if hdr.len() < 12 {
                return Err(format!("short header at 0x{:x}", bytesread));
            }
            let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
            if magic != MAGIC {
                return Err(format!("bad magic 0x{:08x} at 0x{:x}", magic, bytesread));
            }
            let slength = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
            if slength == 0 {
                break;
            }
            // read the chunk
            let mut chunk = Vec::with_capacity(slength);
            let mut rem = slength;
            while rem > 0 {
                let to_read = rem.min(self.read_packet_length).min(0x400000);
                let data = self.session.read_exact(to_read, Duration::from_secs(10))?;
                if data.is_empty() {
                    return Err(format!("USB read failed at 0x{:x}", bytesread));
                }
                chunk.extend_from_slice(&data);
                rem -= data.len();
            }
            if slength > 4 {
                buffer.extend_from_slice(&chunk);
                self.ack(false);
                let ld = chunk.len() as u64;
                bytesread += ld;
                bytestoread = bytestoread.saturating_sub(ld);
            } else if slength == 4 {
                // status flag
                if chunk.len() >= 4 {
                    let flag = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                    if flag != 0 {
                        return Err(format!("read completed with error status 0x{:x}", flag));
                    }
                }
            } else {
                return Err("invalid slength".to_string());
            }
        }
        // final ack
        if let Ok(hdr) = self.session.read_exact(12, Duration::from_secs(5)) {
            if hdr.len() >= 12 {
                let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
                if magic == MAGIC {
                    let slen = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
                    if slen >= 4 {
                        let _ = self.session.read_exact(slen, Duration::from_secs(5));
                    }
                }
            }
        }
        Ok(buffer)
    }

    /// Send CMD_WRITE_DATA params and return true on success.
    pub fn cmd_write_data(&self, addr: u64, size: u64, storage: u32, parttype: u32) -> bool {
        if !self.xsend(&[], cmd::WRITE_DATA) {
            return false;
        }
        if self.status() != 0 {
            return false;
        }
        let mut param = Vec::with_capacity(4 + 4 + 8 + 8 + 8 * 4);
        param.extend_from_slice(&storage.to_le_bytes());
        param.extend_from_slice(&parttype.to_le_bytes());
        param.extend_from_slice(&addr.to_le_bytes());
        param.extend_from_slice(&size.to_le_bytes());
        for _ in 0..8 {
            param.extend_from_slice(&0u32.to_le_bytes());
        }
        let mut pkt = Vec::with_capacity(12);
        pkt.extend_from_slice(&MAGIC.to_le_bytes());
        pkt.extend_from_slice(&1u32.to_le_bytes());
        pkt.extend_from_slice(&(param.len() as u32).to_le_bytes());
        if self.session.write(&pkt).is_err() {
            return false;
        }
        if self.session.write(&param).is_err() {
            return false;
        }
        self.status() == 0
    }

    /// Write `data` to an absolute flash offset using the xflash WRITE_DATA
    /// protocol (0xFEEEEEEF-framed, chunked, with per-chunk checksum + ack).
    pub fn writeflash(&self, addr: u64, data: &[u8]) -> Result<(), String> {
        self.writeflash_typed(addr, data, 1, 8)
    }

    pub fn writeflash_typed(&self, addr: u64, data: &[u8], storage: u32, parttype: u32) -> Result<(), String> {
        if data.is_empty() {
            return Err("writeflash: empty buffer".to_string());
        }
        let mut length = data.len() as u64;
        // pad to 512
        let fill = if length % 512 != 0 { 512 - (length % 512) } else { 0 };
        length += fill;
        if !self.cmd_write_data(addr, length, storage, parttype) {
            return Err("cmd_write_data failed".to_string());
        }
        let mut pos = 0usize;
        let mut bytestowrite = length as usize;
        while bytestowrite > 0 {
            let dsize = bytestowrite.min(self.write_packet_length);
            let mut chunk = vec![0u8; dsize];
            let src_end = (pos + dsize).min(data.len());
            if pos < data.len() {
                let n = src_end - pos;
                chunk[..n].copy_from_slice(&data[pos..src_end]);
            }
            // pad remainder with zeros (fill)
            // checksum = sum of chunk bytes & 0xFFFF
            let checksum: u32 = chunk.iter().map(|&b| b as u32).sum::<u32>() & 0xFFFF;
            // send_param: [0, checksum, chunk]
            let mut param = Vec::with_capacity(4 + 4 + chunk.len());
            param.extend_from_slice(&0u32.to_le_bytes());
            param.extend_from_slice(&checksum.to_le_bytes());
            param.extend_from_slice(&chunk);
            let mut pkt = Vec::with_capacity(12);
            pkt.extend_from_slice(&MAGIC.to_le_bytes());
            pkt.extend_from_slice(&1u32.to_le_bytes());
            pkt.extend_from_slice(&(param.len() as u32).to_le_bytes());
            if self.session.write(&pkt).is_err() {
                return Err(format!("write header failed at 0x{:x}", pos));
            }
            if self.session.write(&param).is_err() {
                return Err(format!("write data failed at 0x{:x}", pos));
            }
            let st = self.status();
            if st != 0 {
                return Err(format!("write status 0x{:x} at 0x{:x}", st, pos));
            }
            bytestowrite -= dsize;
            pos += dsize;
        }
        // CC_OPTIONAL_DOWNLOAD_ACT
        let _ = self.send_devctrl(cmd::CC_OPTIONAL_DOWNLOAD_ACT, None);
        Ok(())
    }

    /// Format a flash region (xflash FORMAT). Returns true on success.
    pub fn formatflash(&self, addr: u64, length: u64) -> bool {
        if !self.xsend(&[], cmd::FORMAT) {
            return false;
        }
        if self.status() != 0 {
            return false;
        }
        // param: storage u32, parttype u32, addr u64, length u64, + 8 u32 nandext
        // Default to emmc user (storage=1, parttype=8).
        let mut param = Vec::with_capacity(4 + 4 + 8 + 8 + 8 * 4);
        param.extend_from_slice(&1u32.to_le_bytes());
        param.extend_from_slice(&8u32.to_le_bytes());
        param.extend_from_slice(&addr.to_le_bytes());
        param.extend_from_slice(&length.to_le_bytes());
        for _ in 0..8 {
            param.extend_from_slice(&0u32.to_le_bytes());
        }
        let mut pkt = Vec::with_capacity(12);
        pkt.extend_from_slice(&MAGIC.to_le_bytes());
        pkt.extend_from_slice(&1u32.to_le_bytes());
        pkt.extend_from_slice(&(param.len() as u32).to_le_bytes());
        if self.session.write(&pkt).is_err() {
            return false;
        }
        if self.session.write(&param).is_err() {
            return false;
        }
        let mut status = self.status();
        while status == 0x40040004 {
            // STATUS_CONTINUE: sleep then ack
            std::thread::sleep(Duration::from_millis(10));
            status = self.ack(true);
        }
        status == 0x40040005 || status == 0
    }

    /// Sync command (xflash SYNC_SIGNAL).
    pub fn sync(&self) -> bool {
        self.xsend(&[], SYNC_SIGNAL)
    }

    /// Setup environment (log level, channel, OS, ufs provision).
    pub fn setup_env(&self) -> bool {
        if !self.xsend(&[], cmd::SETUP_ENVIRONMENT) {
            return false;
        }
        // full param is 5 dwords; send zeros
        let p = vec![0u8; 5 * 4];
        let mut pkt = Vec::with_capacity(12);
        pkt.extend_from_slice(&MAGIC.to_le_bytes());
        pkt.extend_from_slice(&1u32.to_le_bytes());
        pkt.extend_from_slice(&(p.len() as u32).to_le_bytes());
        if self.session.write(&pkt).is_err() {
            return false;
        }
        if self.session.write(&p).is_err() {
            return false;
        }
        self.status() == 0
    }

    /// Setup hardware init params (no config).
    pub fn setup_hw_init(&self) -> bool {
        if !self.xsend(&[], cmd::SETUP_HW_INIT_PARAMS) {
            return false;
        }
        let param = 0u32.to_le_bytes();
        let mut pkt = Vec::with_capacity(12);
        pkt.extend_from_slice(&MAGIC.to_le_bytes());
        pkt.extend_from_slice(&1u32.to_le_bytes());
        pkt.extend_from_slice(&(param.len() as u32).to_le_bytes());
        if self.session.write(&pkt).is_err() {
            return false;
        }
        if self.session.write(&param).is_err() {
            return false;
        }
        self.status() == 0
    }

    /// Boot to a stage-2 address: send BOOT_TO cmd, then addr+length, then data.
    pub fn boot_to(&self, addr: u64, data: &[u8]) -> bool {
        if !self.xsend(&[], cmd::BOOT_TO) {
            return false;
        }
        if self.status() != 0 {
            return false;
        }
        let param = {
            let mut v = Vec::with_capacity(16);
            v.extend_from_slice(&addr.to_le_bytes());
            v.extend_from_slice(&(data.len() as u64).to_le_bytes());
            v
        };
        let mut pkt = Vec::with_capacity(12);
        pkt.extend_from_slice(&MAGIC.to_le_bytes());
        pkt.extend_from_slice(&1u32.to_le_bytes());
        pkt.extend_from_slice(&(param.len() as u32).to_le_bytes());
        if self.session.write(&pkt).is_err() {
            return false;
        }
        if self.session.write(&param).is_err() {
            return false;
        }
        // send_data: chunked write of data
        let mut bytestowrite = data.len();
        let mut pos = 0usize;
        while bytestowrite > 0 {
            let maxout = 0x200usize.min(bytestowrite);
            let chunk = &data[pos..pos + maxout];
            let mut pkt2 = Vec::with_capacity(12);
            pkt2.extend_from_slice(&MAGIC.to_le_bytes());
            pkt2.extend_from_slice(&1u32.to_le_bytes()); // DT_PROTOCOL_FLOW
            pkt2.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
            if self.session.write(&pkt2).is_err() {
                return false;
            }
            if self.session.write(chunk).is_err() {
                return false;
            }
            bytestowrite -= maxout;
            pos += maxout;
        }
        // final status
        let status = self.status();
        status == 0 || status == 0x434E5953u32 as i32
    }

    /// Populate storage info from the device (emmc/ufs/nand/nor/ram).
    pub fn reinit(&mut self) {
        // ram info
        let resp = self.send_devctrl(cmd::GET_RAM_INFO, None);
        if !resp.is_empty() {
            if let Some((sram, dram)) = parse_ram_info(&resp) {
                self.storage.sram = Some(sram);
                self.storage.dram = Some(dram);
            }
        }
        // emmc
        let resp = self.send_devctrl(cmd::GET_EMMC_INFO, None);
        if !resp.is_empty() {
            if let Some(info) = parse_emmc_info(&resp) {
                if info.storage_type != 0 {
                    self.storage.flashtype = "emmc".to_string();
                    self.storage.emmc = Some(info);
                }
            }
        }
        // ufs
        let resp = self.send_devctrl(cmd::GET_UFS_INFO, None);
        if !resp.is_empty() {
            if let Some(info) = parse_ufs_info(&resp) {
                if info.storage_type != 0 && self.storage.flashtype.is_empty() {
                    self.storage.flashtype = "ufs".to_string();
                    self.storage.ufs = Some(info);
                }
            }
        }
        // nand
        let resp = self.send_devctrl(cmd::GET_NAND_INFO, None);
        if !resp.is_empty() {
            if let Some(info) = parse_nand_info(&resp) {
                if info.storage_type != 0 && self.storage.flashtype.is_empty() {
                    self.storage.flashtype = "nand".to_string();
                    self.storage.nand = Some(info);
                }
            }
        }
        // nor
        let resp = self.send_devctrl(cmd::GET_NOR_INFO, None);
        if !resp.is_empty() {
            if let Some(info) = parse_nor_info(&resp) {
                if info.storage_type != 0 && self.storage.flashtype.is_empty() {
                    self.storage.flashtype = "nor".to_string();
                    self.storage.nor = Some(info);
                }
            }
        }
        // packet length
        let resp = self.send_devctrl(cmd::GET_PACKET_LENGTH, None);
        if resp.len() >= 8 {
            self.write_packet_length = u32::from_le_bytes([resp[0], resp[1], resp[2], resp[3]]) as usize;
            self.read_packet_length = u32::from_le_bytes([resp[4], resp[5], resp[6], resp[7]]) as usize;
            if self.write_packet_length == 0 {
                self.write_packet_length = 0x100000;
            }
            if self.read_packet_length == 0 {
                self.read_packet_length = 0x100000;
            }
        }
        // chip id
        let resp = self.send_devctrl(cmd::GET_CHIP_ID, None);
        if resp.len() >= 2 {
            self.chip_id = Some(u16::from_le_bytes([resp[0], resp[1]]));
        }
    }

    /// get_storage equivalent: returns (storage_type, parttype) for a flashtype.
    /// storage: emmc=1. parttype: user=8.
    pub fn default_storage(&self) -> (u32, u32) {
        (1, 8)
    }

    /// Ack helper (no status read). Mirrors mtkclient's ack(rstatus=False).
    pub fn ack(&self, rstatus: bool) -> i32 {
        if rstatus {
            self.status()
        } else {
            0
        }
    }
}

/// Pure helper: parse a 12-byte xflash header. Returns (magic, datatype, length).
pub fn parse_xflash_header(hdr: &[u8]) -> Option<(u32, u32, u32)> {
    if hdr.len() < 12 {
        return None;
    }
    let magic = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    let datatype = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    let length = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    Some((magic, datatype, length))
}


/// Open a full xflash session: BROM handshake, upload stage1, sync, setup,
/// upload stage2, reinit. Returns an XFlashSession ready for read/write.
/// EXPERIMENTAL: requires a stage2 DA binary path.
pub fn open_xflash_session(
    target: &str,
    da1_path: &str,
    da2_path: &str,
) -> Result<XFlashSession, String> {
    // find device
    let dev = crate::mtk_da::find_mtk_dev(target).map_err(|e| e.to_string())?;
    let (iface, in_ep, out_ep) = crate::mtk::find_bulk(&dev).ok_or("no bulk endpoints")?;
    let session = crate::mtk::brom_handshake(&dev, iface, in_ep, out_ep).map_err(|e| e.to_string())?;
    // upload stage1
    let da1_data = std::fs::read(da1_path).map_err(|e| format!("read da1: {e}"))?;
    let (da1_addr, _) = crate::mtk_exploit::parse_preloader(&da1_data);
    session.send_da(da1_addr, da1_data.len(), 0, &da1_data).map_err(|e| format!("send_da stage1: {e}"))?;
    session.jump_da(da1_addr).map_err(|e| format!("jump_da stage1: {e}"))?;
    // sync
    let sync = session.read_exact(1, Duration::from_secs(5)).map_err(|e| format!("sync: {e}"))?;
    if sync.first().copied() != Some(0xC0) {
        return Err(format!("bad sync byte: {:?}", sync));
    }
    let mut xf = XFlashSession::new(session);
    xf.sync();
    xf.setup_env();
    xf.setup_hw_init();
    // upload stage2
    let da2_data = std::fs::read(da2_path).map_err(|e| format!("read da2: {e}"))?;
    if !xf.boot_to(0x40000000, &da2_data) {
        return Err("boot_to stage2 failed".to_string());
    }
    xf.reinit();
    Ok(xf)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_constants_match_mtkclient() {
        // Spot-check a handful of values taken verbatim from xflash_param.py.
        assert_eq!(MAGIC, 0xFEEEEEEF);
        assert_eq!(SYNC_SIGNAL, 0x434E5953);
        assert_eq!(cmd::READ_DATA, 0x010005);
        assert_eq!(cmd::WRITE_DATA, 0x010004);
        assert_eq!(cmd::DEVICE_CTRL, 0x010009);
        assert_eq!(cmd::GET_EMMC_INFO, 0x040001);
        assert_eq!(cmd::GET_PACKET_LENGTH, 0x040007);
        assert_eq!(cmd::CTRL_RAM_TEST, 0x0E0002);
        assert_eq!(MAGIC, 0xFEEEEEEF);
    }

    #[test]
    fn parse_xflash_header_round_trips() {
        let mut hdr = Vec::new();
        hdr.extend_from_slice(&MAGIC.to_le_bytes());
        hdr.extend_from_slice(&1u32.to_le_bytes()); // DT_PROTOCOL_FLOW
        hdr.extend_from_slice(&0x1234u32.to_le_bytes());
        let (m, dt, len) = parse_xflash_header(&hdr).unwrap();
        assert_eq!(m, MAGIC);
        assert_eq!(dt, 1);
        assert_eq!(len, 0x1234);
    }

    #[test]
    fn parse_xflash_header_rejects_short() {
        assert!(parse_xflash_header(&[0u8; 8]).is_none());
    }

    #[test]
    fn parse_emmc_info_round_trips() {
        let mut data = Vec::new();
        data.extend_from_slice(&1u32.to_le_bytes()); // type
        data.extend_from_slice(&512u32.to_le_bytes()); // block_size
        for v in [0x1000u64, 0x2000, 0x3000, 0x4000, 0x5000, 0x6000, 0x7000, 0x8000] {
            data.extend_from_slice(&v.to_le_bytes());
        }
        data.extend_from_slice(&[0xAB; 16]); // cid
        data.extend_from_slice(&0xDEADu64.to_le_bytes()); // fwver
        let info = parse_emmc_info(&data).unwrap();
        assert_eq!(info.storage_type, 1);
        assert_eq!(info.block_size, 512);
        assert_eq!(info.boot1_size, 0x1000);
        assert_eq!(info.user_size, 0x8000);
        assert_eq!(info.cid, vec![0xAB; 16]);
        assert_eq!(info.fwver, 0xDEAD);
    }

    #[test]
    fn parse_emmc_info_rejects_short() {
        assert!(parse_emmc_info(&[0u8; 10]).is_none());
    }

    #[test]
    fn parse_ram_info_32bit() {
        let mut data = vec![0u8; 24];
        data[0..4].copy_from_slice(&1u32.to_le_bytes());
        data[4..8].copy_from_slice(&0x1000u32.to_le_bytes());
        data[8..12].copy_from_slice(&0x2000u32.to_le_bytes());
        let (sram, dram) = parse_ram_info(&data).unwrap();
        assert_eq!(sram.ram_type, 1);
        assert_eq!(sram.base_address, 0x1000);
        assert_eq!(sram.size, 0x2000);
        let _ = dram;
    }

    #[test]
    fn parse_ram_info_rejects_wrong_size() {
        assert!(parse_ram_info(&[0u8; 10]).is_none());
        assert!(parse_ram_info(&[0u8; 32]).is_none());
    }

    #[test]
    fn parse_nand_info_round_trips() {
        let mut data = vec![0u8; 45];
        data[0..4].copy_from_slice(&2u32.to_le_bytes());
        data[4..8].copy_from_slice(&0x1000u32.to_le_bytes()); // page_size
        data[8..12].copy_from_slice(&0x10000u32.to_le_bytes()); // block_size
        data[12..16].copy_from_slice(&0x40u32.to_le_bytes()); // spare_size
        data[16..24].copy_from_slice(&0x1000000u64.to_le_bytes()); // total_size
        data[24..32].copy_from_slice(&0xF00000u64.to_le_bytes()); // available_size
        data[33..45].copy_from_slice(&[0xCD; 12]); // nand_id
        let info = parse_nand_info(&data).unwrap();
        assert_eq!(info.storage_type, 2);
        assert_eq!(info.page_size, 0x1000);
        assert_eq!(info.block_size, 0x10000);
        assert_eq!(info.total_size, 0x1000000);
        assert_eq!(info.nand_id, vec![0xCD; 12]);
    }
}
