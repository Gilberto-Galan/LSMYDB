use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

#[derive(Debug, Clone)]
pub struct BloomFilter {
    bits: Vec<u8>,
    num_bits: usize,
    num_hashes: u32,
}

impl BloomFilter {
    /// Crea un Bloom filter dimensionado para `expected_items` claves
    /// con una tasa aproximada de falsos positivos `false_positive_rate` (ej. 0.01 = 1%).
    pub fn new(expected_items: usize, false_positive_rate: f64) -> Self {
        let n = expected_items.max(1) as f64;
        let p = false_positive_rate.clamp(0.0001, 0.5);

        let ln2 = std::f64::consts::LN_2;
        let ideal_bits = (-n * p.ln() / (ln2 * ln2)).ceil() as usize;
        let num_bits = ideal_bits.max(64);
        let num_bytes = num_bits.div_ceil(8);
        let total_bits = num_bytes * 8;

        let ideal_hashes = ((total_bits as f64 / n) * ln2).round() as u32;
        let num_hashes = ideal_hashes.clamp(1, 12);

        Self {
            bits: vec![0u8; num_bytes],
            num_bits: total_bits,
            num_hashes,
        }
    }

    pub fn from_bytes(bytes: Vec<u8>, num_hashes: u32) -> Self {
        let num_bits = bytes.len() * 8;
        Self {
            bits: bytes,
            num_bits,
            num_hashes: num_hashes.max(1),
        }
    }

    pub fn insert(&mut self, key: &[u8]) {
        let (h1, h2) = Self::two_hashes(key);
        for i in 0..self.num_hashes {
            let bit_idx = self.bit_index(h1, h2, i);
            let byte_idx = bit_idx / 8;
            let mask = 1u8 << (bit_idx % 8);
            self.bits[byte_idx] |= mask;
        }
    }

    pub fn may_contain(&self, key: &[u8]) -> bool {
        if self.num_bits == 0 || self.bits.is_empty() {
            return true;
        }
        let (h1, h2) = Self::two_hashes(key);
        for i in 0..self.num_hashes {
            let bit_idx = self.bit_index(h1, h2, i);
            let byte_idx = bit_idx / 8;
            let mask = 1u8 << (bit_idx % 8);
            if (self.bits[byte_idx] & mask) == 0 {
                return false;
            }
        }
        true
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bits
    }

    pub fn num_hashes(&self) -> u32 {
        self.num_hashes
    }

    fn bit_index(&self, h1: u64, h2: u64, i: u32) -> usize {
        let step = (i as u64).wrapping_mul(h2.max(1));
        (h1.wrapping_add(step) % (self.num_bits as u64)) as usize
    }

    fn two_hashes(key: &[u8]) -> (u64, u64) {
        let mut hasher1 = DefaultHasher::new();
        0x1234_5678_9ABC_DEF0u64.hash(&mut hasher1);
        key.hash(&mut hasher1);
        let h1 = hasher1.finish();

        let mut hasher2 = DefaultHasher::new();
        0xFEDC_BA98_7654_3210u64.hash(&mut hasher2);
        key.hash(&mut hasher2);
        key.len().hash(&mut hasher2);
        let h2 = hasher2.finish();

        (h1, h2)
    }
}