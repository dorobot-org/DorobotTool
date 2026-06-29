//! JointStatePayload 定长二进制格式 (bincode)
//!
//! 主从臂远程控制的新版关节状态报文。相比旧的 `DualArmState`，
//! 新格式携带 magic / version / master_id，使从臂可以校验数据来源
//! 并丢弃非绑定主臂的数据流。
//!
//! 内存布局 (bincode 默认: little-endian, 定长数组无长度前缀):
//! ```text
//! magic         u32      4 bytes
//! version       u16      2 bytes
//! flags         u16      2 bytes
//! master_id_len u8       1 byte
//! master_id     [u8;32]  32 bytes
//! timestamp_us  u64      8 bytes
//! left_angles   [f32;6]  24 bytes
//! right_angles  [f32;6]  24 bytes
//! ----------------------------------
//! 合计                   97 bytes
//! ```

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// 报文 magic number, 用于快速识别新格式并拒绝旧/非法数据
pub const JOINT_STATE_MAGIC: u32 = 0xD0B0_0001;

/// 当前协议版本号
pub const JOINT_STATE_VERSION: u16 = 1;

/// master_id 定长字段容量
pub const MASTER_ID_CAP: usize = 32;

/// 关节状态报文 (定长 97 bytes)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JointStatePayload {
    /// 魔数, 固定 0xD0B0_0001
    pub magic: u32,
    /// 协议版本号
    pub version: u16,
    /// 预留标志位
    pub flags: u16,
    /// master_id 实际字节长度
    pub master_id_len: u8,
    /// master 唯一 ID (UTF-8, 定长 32, 不足补 0)
    pub master_id: [u8; MASTER_ID_CAP],
    /// 微秒时间戳
    pub timestamp_us: u64,
    /// 左臂 6 个关节角
    pub left_angles: [f32; 6],
    /// 右臂 6 个关节角
    pub right_angles: [f32; 6],
}

impl JointStatePayload {
    /// 构造一个新的报文。`master_id` 超过 32 字节时会被截断。
    pub fn new(master_id: &str, left_angles: [f32; 6], right_angles: [f32; 6]) -> Self {
        let mut id_buf = [0u8; MASTER_ID_CAP];
        let bytes = master_id.as_bytes();
        let len = bytes.len().min(MASTER_ID_CAP);
        id_buf[..len].copy_from_slice(&bytes[..len]);

        Self {
            magic: JOINT_STATE_MAGIC,
            version: JOINT_STATE_VERSION,
            flags: 0,
            master_id_len: len as u8,
            master_id: id_buf,
            timestamp_us: chrono::Utc::now().timestamp_micros() as u64,
            left_angles,
            right_angles,
        }
    }

    /// 取回 master_id 字符串
    pub fn master_id_str(&self) -> String {
        let len = (self.master_id_len as usize).min(MASTER_ID_CAP);
        String::from_utf8_lossy(&self.master_id[..len]).into_owned()
    }

    /// 序列化为字节流
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(bincode::serialize(self)?)
    }

    /// 从字节流反序列化, 并校验 magic 与 version
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let payload: JointStatePayload = bincode::deserialize(data)?;
        if payload.magic != JOINT_STATE_MAGIC {
            bail!(
                "JointStatePayload magic 校验失败: 期望 {:#X}, 实际 {:#X}",
                JOINT_STATE_MAGIC,
                payload.magic
            );
        }
        if payload.version != JOINT_STATE_VERSION {
            bail!(
                "JointStatePayload 版本不兼容: 期望 {}, 实际 {}",
                JOINT_STATE_VERSION,
                payload.version
            );
        }
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> JointStatePayload {
        JointStatePayload::new(
            "master-test",
            [1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            [7.0, 8.0, 9.0, 10.0, 11.0, 12.0],
        )
    }

    #[test]
    fn test_payload_size() {
        let p = sample();
        let bytes = bincode::serialize(&p).unwrap();
        assert_eq!(bytes.len(), 97, "序列化后的总字节数必须为 97");
        assert_eq!(bincode::serialized_size(&p).unwrap(), 97);
    }

    #[test]
    fn test_magic_number() {
        assert_eq!(JOINT_STATE_MAGIC, 0xD0B0_0001);
        assert_eq!(sample().magic, 0xD0B0_0001);
    }

    #[test]
    fn test_payload_roundtrip() {
        let p = sample();
        let bytes = p.to_bytes().unwrap();
        let decoded = JointStatePayload::from_bytes(&bytes).unwrap();
        assert_eq!(p, decoded);
    }

    #[test]
    fn test_master_id_encoding() {
        let p = JointStatePayload::new("master-a1b2c3", [0.0; 6], [0.0; 6]);
        assert_eq!(p.master_id_len as usize, "master-a1b2c3".len());
        assert_eq!(p.master_id_str(), "master-a1b2c3");

        // 超长截断
        let long = "x".repeat(40);
        let p2 = JointStatePayload::new(&long, [0.0; 6], [0.0; 6]);
        assert_eq!(p2.master_id_len as usize, MASTER_ID_CAP);
        assert_eq!(p2.master_id_str(), "x".repeat(MASTER_ID_CAP));
    }

    #[test]
    fn test_invalid_magic_rejection() {
        let mut p = sample();
        p.magic = 0xDEAD_BEEF;
        let bytes = bincode::serialize(&p).unwrap();
        assert!(JointStatePayload::from_bytes(&bytes).is_err());
    }

    #[test]
    fn test_version_check() {
        let mut p = sample();
        assert_eq!(p.version, JOINT_STATE_VERSION);

        p.version = 99;
        let bytes = bincode::serialize(&p).unwrap();
        assert!(JointStatePayload::from_bytes(&bytes).is_err());
    }

    #[test]
    fn test_zero_length_master_id() {
        let p = JointStatePayload::new("", [0.0; 6], [0.0; 6]);
        assert_eq!(p.master_id_len, 0);
        assert_eq!(p.master_id_str(), "");

        let bytes = p.to_bytes().unwrap();
        assert_eq!(bytes.len(), 97);
        let decoded = JointStatePayload::from_bytes(&bytes).unwrap();
        assert_eq!(p, decoded);
    }
}
