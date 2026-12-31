//! 打开的解封装器，以及把 Rust 的读取对象接成 FFmpeg 的输入

use std::{
    ffi::{CString, c_int, c_void},
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    ops::{Deref, DerefMut},
    ptr,
};

use ffmpeg::{ffi, format::context};
use ffmpeg_the_third as ffmpeg;

const BUFFER: usize = 32768;

/// 解封装器。自定义输入在解封装器关闭后释放，字段顺序不能调换
pub(crate) struct Input {
    input: context::Input,
    _stream: Option<Stream>,
}

impl From<context::Input> for Input {
    fn from(input: context::Input) -> Self {
        Self { input, _stream: None }
    }
}

impl Deref for Input {
    type Target = context::Input;

    fn deref(&self) -> &Self::Target {
        &self.input
    }
}

impl DerefMut for Input {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.input
    }
}

struct Opaque<T> {
    stream: T,
    /// FFmpeg 的缓冲区可能没有初始化，先读到这里再复制过去
    scratch: Vec<u8>,
}

pub(super) struct Stream {
    context: *mut ffi::AVIOContext,
    release: unsafe fn(*mut c_void),
}

// 读取对象要求 `Send`，FFmpeg 只在持有解封装器的线程里调用它
unsafe impl Send for Stream {}

impl Stream {
    pub(super) fn from_read<T: Read + Send + 'static>(stream: T) -> Result<Self, ffmpeg::Error> {
        Self::new(stream, None)
    }

    pub(super) fn from_read_seek<T: Read + Seek + Send + 'static>(stream: T) -> Result<Self, ffmpeg::Error> {
        Self::new(stream, Some(seek::<T>))
    }

    fn new<T: Read + Send + 'static>(
        stream: T,
        seek: Option<unsafe extern "C" fn(*mut c_void, i64, c_int) -> i64>,
    ) -> Result<Self, ffmpeg::Error> {
        let memory = ffmpeg::Error::Other { errno: libc::ENOMEM };

        unsafe {
            let buffer = ffi::av_mallocz(BUFFER);

            if buffer.is_null() {
                return Err(memory);
            }

            let opaque = Box::into_raw(Box::new(Opaque { stream, scratch: vec![0; BUFFER] })).cast::<c_void>();
            let context = ffi::avio_alloc_context(buffer.cast(), BUFFER as c_int, 0, opaque, Some(read::<T>), None, seek);

            if context.is_null() {
                ffi::av_free(buffer);
                release::<T>(opaque);

                return Err(memory);
            }

            Ok(Self { context, release: release::<T> })
        }
    }

    /// 打开解封装器并读取流信息。`name` 用于判断格式，不允许 FFmpeg 再打开其他地址
    pub(super) fn open(self, name: Option<&str>) -> Result<Input, ffmpeg::Error> {
        let name = name.and_then(|name| CString::new(name).ok());

        unsafe {
            let mut context = ffi::avformat_alloc_context();

            if context.is_null() {
                return Err(ffmpeg::Error::Other { errno: libc::ENOMEM });
            }

            (*context).pb = self.context;
            (*context).flags |= ffi::AVFMT_FLAG_CUSTOM_IO as c_int;

            let mut options = ptr::null_mut();

            ffi::av_dict_set(&mut options, c"protocol_whitelist".as_ptr(), c"none".as_ptr(), 0);

            let opened =
                ffi::avformat_open_input(&mut context, name.as_ref().map_or(ptr::null(), |name| name.as_ptr()), ptr::null(), &mut options);

            ffi::av_dict_free(&mut options);

            // 打开失败时 FFmpeg 已释放解封装器
            if opened < 0 {
                return Err(opened.into());
            }

            let input = context::Input::wrap(context);
            let found = ffi::avformat_find_stream_info(context, ptr::null_mut());

            if found < 0 {
                drop(input);

                return Err(found.into());
            }

            Ok(Input { input, _stream: Some(self) })
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            let opaque = (*self.context).opaque;

            ffi::av_freep((&raw mut (*self.context).buffer).cast());
            ffi::avio_context_free(&mut self.context);
            (self.release)(opaque);
        }
    }
}

unsafe fn release<T>(opaque: *mut c_void) {
    drop(unsafe { Box::from_raw(opaque.cast::<Opaque<T>>()) });
}

fn code(error: &io::Error) -> c_int {
    match error.kind() {
        ErrorKind::UnexpectedEof => ffi::AVERROR_EOF,
        ErrorKind::TimedOut => ffi::AVERROR(libc::ETIMEDOUT),
        _ => ffi::AVERROR(libc::EIO),
    }
}

unsafe extern "C" fn read<T: Read>(opaque: *mut c_void, buffer: *mut u8, size: c_int) -> c_int {
    let Some(size) = usize::try_from(size).ok().filter(|size| *size > 0) else { return ffi::AVERROR(libc::EINVAL) };
    let opaque = unsafe { &mut *opaque.cast::<Opaque<T>>() };

    if opaque.scratch.len() < size {
        opaque.scratch.resize(size, 0);
    }

    loop {
        return match opaque.stream.read(&mut opaque.scratch[..size]) {
            Ok(0) => ffi::AVERROR_EOF,
            Ok(count) if count <= size => {
                unsafe { ptr::copy_nonoverlapping(opaque.scratch.as_ptr(), buffer, count) };
                count as c_int
            }
            Ok(_) => ffi::AVERROR(libc::EIO),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => code(&error),
        };
    }
}

unsafe extern "C" fn seek<T: Seek>(opaque: *mut c_void, offset: i64, whence: c_int) -> i64 {
    let stream = &mut unsafe { &mut *opaque.cast::<Opaque<T>>() }.stream;
    let position = |value: u64| i64::try_from(value).unwrap_or_else(|_| i64::from(ffi::AVERROR(libc::EIO)));
    let whence = whence & !(ffi::AVSEEK_FORCE as c_int);

    let result = if whence == ffi::AVSEEK_SIZE as c_int {
        stream.stream_position().and_then(|current| {
            let end = stream.seek(SeekFrom::End(0))?;

            stream.seek(SeekFrom::Start(current))?;

            Ok(end)
        })
    } else {
        let from = match (whence, u64::try_from(offset)) {
            (0, Ok(start)) => SeekFrom::Start(start),
            (1, _) => SeekFrom::Current(offset),
            (2, _) => SeekFrom::End(offset),
            _ => return i64::from(ffi::AVERROR(libc::EINVAL)),
        };

        stream.seek(from)
    };

    result.map_or_else(|error| i64::from(code(&error)), position)
}
