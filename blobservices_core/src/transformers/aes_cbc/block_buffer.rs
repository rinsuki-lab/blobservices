pub struct BlockBuffer {
    block: [u8; 16],
    pointer: usize,
}

impl BlockBuffer {
    pub fn new() -> BlockBuffer {
        BlockBuffer {
            block: [0; _],
            pointer: 0,
        }
    }

    pub fn append<'a>(&mut self, buf: &'a [u8]) -> &'a [u8] {
        let dst_last = (self.pointer + buf.len()).min(self.block.len());
        if dst_last == self.pointer {
            return buf;
        }

        let (src, remain) = buf.split_at(dst_last - self.pointer);
        let dst = &mut self.block[self.pointer..dst_last];
        dst.copy_from_slice(src);
        self.pointer = dst_last;

        remain
    }

    pub fn pop_if_done(&mut self) -> Option<&[u8; 16]> {
        if self.pointer != self.block.len() {
            return None;
        }
        self.pointer = 0;

        Some(&self.block)
    }
}
