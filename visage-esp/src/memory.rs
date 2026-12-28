use std::fmt;

pub const MIN_POINTER: u64 = 0x1_0000;
pub const MAX_POINTER: u64 = 0x7fff_fffe_ffff;

pub fn is_pointer(pointer: u64) -> bool {
    (MIN_POINTER..=MAX_POINTER).contains(&pointer)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MemoryError {
    InvalidAddress(u64),
    InvalidSize(usize),
    PartialRead {
        address: u64,
        expected: usize,
        actual: usize,
    },
    Os {
        operation: &'static str,
        code: u32,
    },
}

impl fmt::Display for MemoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress(address) => write!(formatter, "invalid address 0x{address:X}"),
            Self::InvalidSize(size) => write!(formatter, "invalid read size {size}"),
            Self::PartialRead {
                address,
                expected,
                actual,
            } => write!(formatter, "read 0x{address:X}: {actual}/{expected} bytes"),
            Self::Os { operation, code } => write!(formatter, "{operation}: Windows error {code}"),
        }
    }
}

pub trait ReadMemory {
    fn read_memory(&self, address: u64, buffer: &mut [u8]) -> Result<usize, MemoryError>;

    fn read_exact(&self, address: u64, buffer: &mut [u8]) -> Result<(), MemoryError> {
        validate_range(address, buffer.len())?;
        let actual = self.read_memory(address, buffer)?;
        if actual != buffer.len() {
            return Err(MemoryError::PartialRead {
                address,
                expected: buffer.len(),
                actual,
            });
        }
        Ok(())
    }

    fn read_u64(&self, address: u64) -> Result<u64, MemoryError> {
        Ok(u64::from_le_bytes(self.read_array(address)?))
    }

    fn read_array<const N: usize>(&self, address: u64) -> Result<[u8; N], MemoryError> {
        let mut buffer = [0; N];
        self.read_exact(address, &mut buffer)?;
        Ok(buffer)
    }

    fn pointer(&self, address: u64) -> Option<u64> {
        let pointer = self.read_u64(address).ok()?;
        is_pointer(pointer).then_some(pointer)
    }
}

pub fn validate_range(address: u64, size: usize) -> Result<(), MemoryError> {
    if size == 0 || size > 16 * 1024 * 1024 {
        return Err(MemoryError::InvalidSize(size));
    }
    let end = address
        .checked_add(size as u64 - 1)
        .ok_or(MemoryError::InvalidAddress(address))?;
    if address < MIN_POINTER || end > MAX_POINTER {
        return Err(MemoryError::InvalidAddress(address));
    }
    Ok(())
}

/// Split large reads at page boundaries. A failed page does not invalidate its neighbours.
pub fn read_pages(memory: &impl ReadMemory, address: u64, size: usize) -> (Vec<u8>, Vec<bool>) {
    let mut data = vec![0; size];
    let mut valid = vec![false; size];
    let mut offset = 0;
    while offset < size {
        let current = address + offset as u64;
        let count = (0x1000 - (current as usize & 0xFFF)).min(size - offset);
        if memory
            .read_exact(current, &mut data[offset..offset + count])
            .is_ok()
        {
            valid[offset..offset + count].fill(true);
        }
        offset += count;
    }
    (data, valid)
}

#[cfg(test)]
pub struct TestMemory {
    pub base: u64,
    pub bytes: Vec<u8>,
    pub calls: std::cell::Cell<usize>,
    pub reads: std::cell::RefCell<Vec<(u64, usize)>>,
}

#[cfg(test)]
impl TestMemory {
    pub fn new(base: u64, size: usize) -> Self {
        Self {
            base,
            bytes: vec![0; size],
            calls: std::cell::Cell::new(0),
            reads: std::cell::RefCell::new(Vec::new()),
        }
    }

    pub fn reset_reads(&self) {
        self.calls.set(0);
        self.reads.borrow_mut().clear();
    }

    pub fn reads(&self) -> Vec<(u64, usize)> {
        self.reads.borrow().clone()
    }

    pub fn put(&mut self, offset: usize, bytes: &[u8]) {
        self.bytes[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    pub fn pointer_at(&mut self, offset: usize, pointer: u64) {
        self.put(offset, &pointer.to_le_bytes());
    }
}

#[cfg(test)]
impl ReadMemory for TestMemory {
    fn read_memory(&self, address: u64, buffer: &mut [u8]) -> Result<usize, MemoryError> {
        self.calls.set(self.calls.get() + 1);
        self.reads.borrow_mut().push((address, buffer.len()));
        let offset = address
            .checked_sub(self.base)
            .ok_or(MemoryError::InvalidAddress(address))?;
        let end = offset
            .checked_add(buffer.len() as u64)
            .ok_or(MemoryError::InvalidAddress(address))?;
        if end > self.bytes.len() as u64 {
            return Err(MemoryError::InvalidAddress(address));
        }
        buffer.copy_from_slice(&self.bytes[offset as usize..end as usize]);
        Ok(buffer.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_range_matches_original_client() {
        assert!(!is_pointer(0));
        assert!(!is_pointer(0xFFFF));
        assert!(is_pointer(0x10000));
        assert!(is_pointer(MAX_POINTER));
        assert!(!is_pointer(MAX_POINTER + 1));
    }

    #[test]
    fn checked_ranges_reject_overflow() {
        assert!(validate_range(MAX_POINTER - 15, 16).is_ok());
        assert!(validate_range(MAX_POINTER, 2).is_err());
        assert!(validate_range(u64::MAX, 16).is_err());
        assert!(validate_range(MIN_POINTER, 0).is_err());
    }

    #[test]
    fn complete_reads_only() {
        let memory = TestMemory::new(0x10000, 16);
        assert!(memory.read_exact(0x10000, &mut [0; 16]).is_ok());
        assert!(memory.read_exact(0x10000, &mut [0; 17]).is_err());
    }
}
