#![no_std]
#![forbid(unsafe_code)]
#![warn(clippy::unwrap_used)]
#![cfg_attr(not(test), warn(clippy::too_many_lines))]

extern crate alloc;

use alloc::string::String;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BufferError {
    AllocationFailed,
}

#[derive(Default, Debug)]
pub struct BufferPlatform {
    stdout: String,
    stderr: String,
}

impl BufferPlatform {
    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    fn append(output: &mut String, text: &str) -> Result<(), BufferError> {
        output
            .try_reserve(text.len())
            .map_err(|_| BufferError::AllocationFailed)?;
        output.push_str(text);
        Ok(())
    }
}

impl wizrt::Platform for BufferPlatform {
    type Error = BufferError;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error> {
        Self::append(&mut self.stdout, text)
    }

    fn stderr(&mut self, text: &str) -> Result<(), Self::Error> {
        Self::append(&mut self.stderr, text)
    }
}
