// SPDX-License-Identifier: Apache-2.0
// Copyright Russ Cam and contributors.

//! A reader of the bytes of an EventPipe event.
//!
//! The values of an event follow one another without padding, in the layout that
//! [`EventValue`](crate::EventValue) writes. Nothing in the bytes says where a value
//! ends or what it is: the reader of an event knows its fields from the definition of
//! the event, and asks for them in order.
use super::event_pipe::UNIX_EPOCH_FILE_TIME;
use crate::{Error, Result, sys};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The bytes end before the value that was asked for does.
const SHORT: Error = Error::InvalidNativeData("an EventPipe payload ends inside a value");

/// A cursor over the values of an EventPipe event, or over its description.
///
/// Each method reads the next value and moves past it. A read that fails leaves the
/// cursor where it was. Every read checks the bytes that are left, so a reader that
/// asks for the wrong fields gets an error or other values, and never bytes from
/// outside the event.
///
/// ```
/// use clr_profiler::EventPayload;
///
/// // A 32-bit count, a string and an array of two 16-bit numbers.
/// let bytes = [7, 0, 0, 0, b'o', 0, b'k', 0, 0, 0, 2, 0, 1, 0, 2, 0];
/// let mut payload = EventPayload::new(&bytes);
/// assert_eq!(payload.u32()?, 7);
/// assert_eq!(payload.string()?, "ok");
/// let length = payload.array_length()?;
/// let numbers: Vec<u16> = (0..length).map(|_| payload.u16()).collect::<Result<_, _>>()?;
/// assert_eq!(numbers, [1, 2]);
/// assert!(payload.is_empty());
/// # Ok::<(), clr_profiler::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EventPayload<'a> {
    rest: &'a [u8],
}

macro_rules! numbers {
    ($($(#[$doc:meta])* $name:ident: $type:ty),* $(,)?) => {$(
        $(#[$doc])*
        ///
        /// # Errors
        /// [`Error::InvalidNativeData`] if fewer bytes are left than the value has.
        pub fn $name(&mut self) -> Result<$type> {
            self.array().map(<$type>::from_le_bytes)
        }
    )*};
}

impl<'a> EventPayload<'a> {
    /// Read `data` from its start.
    #[must_use]
    pub const fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }

    /// The bytes that have not been read.
    #[must_use]
    pub const fn remaining(&self) -> &'a [u8] {
        self.rest
    }

    /// Whether every byte has been read.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    /// Read the next `length` bytes as they are, for a value that this reader has no
    /// method for.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if fewer than `length` bytes are left.
    pub fn bytes(&mut self, length: usize) -> Result<&'a [u8]> {
        let (value, rest) = self.rest.split_at_checked(length).ok_or(SHORT)?;
        self.rest = rest;
        Ok(value)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (value, rest) = self.rest.split_first_chunk::<N>().ok_or(SHORT)?;
        self.rest = rest;
        Ok(*value)
    }

    /// Read a Boolean, which is four bytes: zero is `false` and anything else `true`.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if fewer than four bytes are left.
    pub fn bool(&mut self) -> Result<bool> {
        self.u32().map(|value| value != 0)
    }

    /// Read a UTF-16 code unit, which is how a .NET `char` is written.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if fewer than two bytes are left.
    pub fn char(&mut self) -> Result<u16> {
        self.u16()
    }

    numbers! {
        /// Read a signed 8-bit integer.
        i8: i8,
        /// Read an unsigned 8-bit integer.
        u8: u8,
        /// Read a signed 16-bit integer.
        i16: i16,
        /// Read an unsigned 16-bit integer.
        u16: u16,
        /// Read a signed 32-bit integer.
        i32: i32,
        /// Read an unsigned 32-bit integer.
        u32: u32,
        /// Read a signed 64-bit integer.
        i64: i64,
        /// Read an unsigned 64-bit integer.
        u64: u64,
        /// Read a 32-bit floating-point number.
        f32: f32,
        /// Read a 64-bit floating-point number.
        f64: f64,
        /// Read a number of the size of a pointer of this process, which is how the
        /// runtime writes an address or one of its identifiers.
        pointer: usize,
    }

    /// Read a GUID in the native field layout.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if fewer than 16 bytes are left.
    pub fn guid(&mut self) -> Result<sys::GUID> {
        let mut bytes = Self::new(self.bytes(16)?);
        Ok(sys::GUID {
            data1: bytes.u32()?,
            data2: bytes.u16()?,
            data3: bytes.u16()?,
            data4: bytes.array()?,
        })
    }

    /// Read a string and return its UTF-16 code units as bytes, without the zero unit
    /// that ends it and without allocating.
    ///
    /// The bytes are little-endian pairs. They are not aligned, so they are not
    /// returned as `u16`.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if the bytes end before a zero unit does.
    pub fn string_units(&mut self) -> Result<&'a [u8]> {
        let units = self
            .rest
            .as_chunks::<2>()
            .0
            .iter()
            .position(|unit| *unit == [0, 0])
            .ok_or(Error::InvalidNativeData(
                "a string of an EventPipe payload has no end",
            ))?;
        let value = self.bytes(units * 2)?;
        self.bytes(2)?;
        Ok(value)
    }

    /// Read a string, which is UTF-16 code units and a zero unit.
    ///
    /// A code unit that is half of a pair without the other half is read as U+FFFD.
    /// The string is allocated; [`string_units`](Self::string_units) reads one without
    /// allocating.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if the bytes end before a zero unit does.
    pub fn string(&mut self) -> Result<String> {
        let units = self
            .string_units()?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit));
        Ok(char::decode_utf16(units)
            .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect())
    }

    /// Read a date and time, which is a Windows file time: the 100 nanosecond
    /// intervals since the start of the year 1601.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if fewer than eight bytes are left, or if the time
    /// is one that a [`SystemTime`] of this platform cannot hold. The value is then
    /// not read, and [`i64`](Self::i64) reads the file time itself.
    pub fn date_time(&mut self) -> Result<SystemTime> {
        let mut ahead = *self;
        let intervals = i128::from(ahead.i64()?) - UNIX_EPOCH_FILE_TIME;
        let offset = |intervals: u128| {
            let seconds = u64::try_from(intervals / 10_000_000).ok()?;
            // The remainder is less than a second of intervals, so it fits.
            Some(Duration::new(
                seconds,
                (intervals % 10_000_000) as u32 * 100,
            ))
        };
        let time = if intervals >= 0 {
            offset(intervals.unsigned_abs()).and_then(|after| UNIX_EPOCH.checked_add(after))
        } else {
            offset(intervals.unsigned_abs()).and_then(|before| UNIX_EPOCH.checked_sub(before))
        };
        let time = time.ok_or(Error::InvalidNativeData(
            "a time of an EventPipe payload is out of range",
        ))?;
        *self = ahead;
        Ok(time)
    }

    /// Read the count that starts an array, which is 16 bits. The elements follow it,
    /// and are read one at a time.
    ///
    /// # Errors
    /// [`Error::InvalidNativeData`] if fewer than two bytes are left.
    pub fn array_length(&mut self) -> Result<usize> {
        self.u16().map(usize::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_value_is_read_at_its_size_and_the_cursor_moves_past_it() {
        let bytes: Vec<u8> = (1..=64).collect();
        let mut payload = EventPayload::new(&bytes);
        assert_eq!(payload.u8(), Ok(1));
        assert_eq!(payload.i8(), Ok(2));
        assert_eq!(payload.u16(), Ok(0x0403));
        assert_eq!(payload.i16(), Ok(0x0605));
        assert_eq!(payload.u32(), Ok(0x0a09_0807));
        assert_eq!(payload.i32(), Ok(0x0e0d_0c0b));
        assert_eq!(payload.u64(), Ok(0x1615_1413_1211_100f));
        assert_eq!(payload.i64(), Ok(0x1e1d_1c1b_1a19_1817));
        assert_eq!(payload.f32(), Ok(f32::from_le_bytes([31, 32, 33, 34])));
        assert_eq!(
            payload.f64(),
            Ok(f64::from_le_bytes([35, 36, 37, 38, 39, 40, 41, 42]))
        );
        assert_eq!(payload.char(), Ok(0x2c2b));
        assert_eq!(payload.bool(), Ok(true));
        assert_eq!(payload.bytes(3), Ok(&[49, 50, 51][..]));
        let pointer = payload.pointer().unwrap();
        assert_eq!(pointer.to_le_bytes()[0], 52);
        assert_eq!(payload.remaining().len(), 64 - 51 - size_of::<usize>());

        let mut zero = EventPayload::new(&[0, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(zero.bool(), Ok(false));
        assert_eq!(zero.bool(), Ok(true));
        assert!(zero.is_empty());
    }

    #[test]
    fn a_guid_is_read_in_the_native_field_layout() {
        let bytes: Vec<u8> = (1..=16).collect();
        let mut payload = EventPayload::new(&bytes);
        assert_eq!(
            payload.guid(),
            Ok(sys::GUID {
                data1: 0x0403_0201,
                data2: 0x0605,
                data3: 0x0807,
                data4: [9, 10, 11, 12, 13, 14, 15, 16],
            })
        );
        assert!(payload.is_empty());
    }

    #[test]
    fn a_string_ends_at_its_zero_unit_and_keeps_what_follows() {
        let text = "caf\u{e9} \u{1f980}";
        let mut bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let units = bytes.clone();
        bytes.extend([0, 0, 9]);
        let mut payload = EventPayload::new(&bytes);
        assert_eq!(payload.string().as_deref(), Ok(text));
        assert_eq!(payload.remaining(), [9]);

        let mut payload = EventPayload::new(&bytes);
        assert_eq!(payload.string_units(), Ok(&units[..]));
        assert_eq!(payload.u8(), Ok(9));

        // A zero byte that is half of a unit does not end a string, and a zero unit
        // is looked for at even offsets only.
        let mut payload = EventPayload::new(&[0x00, 0x01, 0x00, 0x00, 0x41, 0x00]);
        assert_eq!(payload.string().as_deref(), Ok("\u{100}"));
        assert_eq!(payload.remaining(), [0x41, 0x00]);

        let mut empty = EventPayload::new(&[0, 0]);
        assert_eq!(empty.string().as_deref(), Ok(""));
        assert!(empty.is_empty());

        // Half of a surrogate pair is replaced and the rest is kept.
        let mut lone = EventPayload::new(&[0x00, 0xd8, 0x41, 0x00, 0x00, 0x00]);
        assert_eq!(lone.string().as_deref(), Ok("\u{fffd}A"));
    }

    #[test]
    fn a_time_is_read_as_the_file_time_that_was_written() {
        let read = |file_time: i64| EventPayload::new(&file_time.to_le_bytes()).date_time();
        let epoch = 116_444_736_000_000_000;
        assert_eq!(read(epoch), Ok(UNIX_EPOCH));
        assert_eq!(
            read(epoch + 10_000_001),
            Ok(UNIX_EPOCH + Duration::new(1, 100))
        );
        assert_eq!(
            read(epoch - 10_000_001),
            Ok(UNIX_EPOCH - Duration::new(1, 100))
        );
        // The last instant of the year 9999, which is the latest that is written.
        let last = 2_650_467_743_999_999_999;
        assert_eq!(
            read(last),
            Ok(UNIX_EPOCH + Duration::new(253_402_300_799, 999_999_900))
        );
    }

    #[test]
    fn a_read_past_the_end_fails_and_leaves_the_cursor_where_it_was() {
        let bytes = [1, 2, 3];
        let mut payload = EventPayload::new(&bytes);
        assert_eq!(payload.u32(), Err(SHORT));
        assert_eq!(payload.bool(), Err(SHORT));
        assert_eq!(payload.u64(), Err(SHORT));
        assert_eq!(payload.f64(), Err(SHORT));
        assert_eq!(payload.guid(), Err(SHORT));
        assert_eq!(payload.date_time(), Err(SHORT));
        assert_eq!(payload.bytes(4), Err(SHORT));
        assert_eq!(payload.bytes(usize::MAX), Err(SHORT));
        assert!(matches!(payload.string(), Err(Error::InvalidNativeData(_))));
        assert!(matches!(
            payload.string_units(),
            Err(Error::InvalidNativeData(_))
        ));
        assert_eq!(payload.remaining(), bytes);
        assert_eq!(payload.u16(), Ok(0x0201));
        assert_eq!(payload.array_length(), Err(SHORT));
        assert_eq!(payload.u8(), Ok(3));
        assert_eq!(payload.u8(), Err(SHORT));
        assert_eq!(
            EventPayload::new(&[]).string(),
            Err(Error::InvalidNativeData(
                "a string of an EventPipe payload has no end",
            ))
        );
    }
}
