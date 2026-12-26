//! The part of the C interface of GStreamer that is used, and wrappers that release what they
//! hold. The layout of the structures is public and does not change within GStreamer 1.x.

use super::runtime::Libraries;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void};
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub type Ptr = *mut c_void;

/// No time is known.
pub const NO_TIME: u64 = u64::MAX;
/// A larger buffer cannot be right.
const MAX_BUFFER: usize = 256 * 1024 * 1024;

const FORMAT_TIME: c_int = 3;
const MAP_READ: c_int = 1;
const SEEK_NONE: c_int = 0;
const SEEK_SET: c_int = 1;

pub const SEEK_FLUSH: c_int = 1;
pub const SEEK_ACCURATE: c_int = 2;
pub const SEEK_KEY_UNIT: c_int = 4;
pub const SEEK_SNAP_AFTER: c_int = 64;

pub const MESSAGE_EOS: c_int = 1;
pub const MESSAGE_ERROR: c_int = 1 << 1;
pub const MESSAGE_ASYNC_DONE: c_int = 1 << 21;

pub const PROBE_BUFFER: c_uint = 1 << 4;
pub const PROBE_EVENT_DOWNSTREAM: c_uint = 1 << 6;

const EVENT_FLUSH_START: c_int = 2563;
const EVENT_CAPS: c_int = 12814;
const EVENT_SEGMENT: c_int = 17934;

/// What becomes of data that a pad probe has seen.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Drop = 0,
    Pass = 1,
    /// Passes, and the probe is not called again
    Remove = 2,
}

pub type ProbeCallback = unsafe extern "C" fn(Ptr, *mut ProbeInfo, Ptr) -> Verdict;
pub type BusCallback = unsafe extern "C" fn(Ptr, *mut Message, Ptr) -> c_int;
pub type Release = unsafe extern "C" fn(Ptr);

#[repr(C)]
pub struct MiniObject {
    gtype: usize,
    refcount: c_int,
    lock_state: c_int,
    flags: c_uint,
    copy: Ptr,
    dispose: Ptr,
    free: Ptr,
    private_number: c_uint,
    private_pointer: Ptr,
}

#[repr(C)]
pub struct Message {
    object: MiniObject,
    pub kind: c_int,
}

#[repr(C)]
struct Buffer {
    object: MiniObject,
    pool: Ptr,
    pts: u64,
    dts: u64,
}

#[repr(C)]
struct RawEvent {
    object: MiniObject,
    kind: c_int,
}

#[repr(C)]
struct Segment {
    flags: c_int,
    rate: f64,
    applied_rate: f64,
    format: c_int,
    base: u64,
    offset: u64,
    start: u64,
    stop: u64,
    time: u64,
}

#[repr(C)]
pub struct ProbeInfo {
    kind: c_uint,
    id: c_ulong,
    data: Ptr,
}

#[repr(C)]
struct MapInfo {
    memory: Ptr,
    flags: c_int,
    data: *const u8,
    size: usize,
    max_size: usize,
    user_data: [Ptr; 4],
    reserved: [Ptr; 4],
}

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

macro_rules! functions {
    ($($library:ident $name:ident($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Functions {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Functions {
            /// # Safety
            /// The libraries must be GLib and GStreamer 1.x, and must stay loaded.
            pub unsafe fn load(libraries: &Libraries) -> Result<Self, libloading::Error> {
                // SAFETY: the signatures are those of the C headers
                Ok(Self { $($name: unsafe { *libraries.$library.get(concat!(stringify!($name), "\0").as_bytes())? },)* })
            }
        }
    };
}

functions! {
    glib g_error_free(*mut GError);
    glib g_free(Ptr);
    gstreamer gst_init_check(Ptr, Ptr, *mut *mut GError) -> c_int;
    gstreamer gst_version(*mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint);
    gstreamer gst_parse_launch(*const c_char, *mut *mut GError) -> Ptr;
    gstreamer gst_bin_get_by_name(Ptr, *const c_char) -> Ptr;
    gstreamer gst_object_unref(Ptr);
    gstreamer gst_mini_object_unref(Ptr);
    gstreamer gst_mini_object_copy(Ptr) -> Ptr;
    gstreamer gst_element_set_state(Ptr, c_int) -> c_int;
    gstreamer gst_element_get_state(Ptr, *mut c_int, *mut c_int, u64) -> c_int;
    gstreamer gst_element_get_static_pad(Ptr, *const c_char) -> Ptr;
    gstreamer gst_element_query_position(Ptr, c_int, *mut i64) -> c_int;
    gstreamer gst_event_new_seek(f64, c_int, c_int, c_int, i64, c_int, i64) -> Ptr;
    gstreamer gst_event_parse_segment(Ptr, *mut *const Segment);
    gstreamer gst_event_parse_caps(Ptr, *mut Ptr);
    gstreamer gst_event_new_caps(Ptr) -> Ptr;
    gstreamer gst_event_get_structure(Ptr) -> *const c_void;
    gstreamer gst_event_writable_structure(Ptr) -> Ptr;
    gstreamer gst_caps_get_structure(Ptr, c_uint) -> Ptr;
    gstreamer gst_structure_get_value(*const c_void, *const c_char) -> *const c_void;
    gstreamer gst_structure_set_value(Ptr, *const c_char, *const c_void);
    gstreamer gst_structure_remove_field(Ptr, *const c_char);
    gstreamer gst_pad_add_probe(Ptr, c_uint, ProbeCallback, Ptr, Option<Release>) -> c_ulong;
    gstreamer gst_pad_remove_probe(Ptr, c_ulong);
    gstreamer gst_pad_send_event(Ptr, Ptr) -> c_int;
    gstreamer gst_pipeline_get_bus(Ptr) -> Ptr;
    gstreamer gst_bus_set_sync_handler(Ptr, Option<BusCallback>, Ptr, Option<Release>);
    gstreamer gst_bus_timed_pop_filtered(Ptr, u64, c_int) -> *mut Message;
    gstreamer gst_message_parse_error(*mut Message, *mut *mut GError, *mut *mut c_char);
    gstreamer gst_sample_get_buffer(Ptr) -> *mut Buffer;
    gstreamer gst_buffer_map(*mut Buffer, *mut MapInfo, c_int) -> c_int;
    gstreamer gst_buffer_unmap(*mut Buffer, *mut MapInfo);
    app gst_app_sink_try_pull_sample(Ptr, u64) -> Ptr;
    app gst_app_sink_is_eos(Ptr) -> c_int;
}

/// A text for C. The names used here have no zeros in them, so nothing is cut off.
fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

fn nanoseconds(time: Duration) -> u64 {
    u64::try_from(time.as_nanos()).unwrap_or(u64::MAX - 1)
}

impl Functions {
    pub fn init(&self) -> Result<(), String> {
        let mut error = null_mut();
        // SAFETY: GStreamer allows the arguments of the program to be left out
        if unsafe { (self.gst_init_check)(null_mut(), null_mut(), &mut error) } != 0 {
            return Ok(());
        }
        Err(self.take_error(error).unwrap_or_else(|| "gst_init_check failed".to_owned()))
    }

    pub fn version(&self) -> [u32; 4] {
        let [mut major, mut minor, mut micro, mut nano] = [0; 4];
        // SAFETY: all four can be written to
        unsafe { (self.gst_version)(&mut major, &mut minor, &mut micro, &mut nano) };
        [major, minor, micro, nano]
    }

    /// The text of an error, which is freed.
    fn take_error(&self, error: *mut GError) -> Option<String> {
        if error.is_null() {
            return None;
        }
        // SAFETY: GLib gave a valid error, which now belongs to us
        let message = unsafe {
            let message = (*error).message;
            let text = (!message.is_null()).then(|| CStr::from_ptr(message).to_string_lossy().into_owned());
            (self.g_error_free)(error);
            text
        };
        Some(message.filter(|text| !text.is_empty()).unwrap_or_else(|| "unknown error".to_owned()))
    }

    /// Makes a pipeline from its description.
    pub fn parse(&'static self, description: &str) -> Result<Object, String> {
        let description = c_string(description);
        let mut error = null_mut();
        // SAFETY: the description ends with a zero
        let pipeline = unsafe { (self.gst_parse_launch)(description.as_ptr(), &mut error) };
        let pipeline = Object::new(self, pipeline);
        // with an error there may still be a part of the pipeline
        match (self.take_error(error), pipeline) {
            (Some(error), _) => Err(error),
            (None, Some(pipeline)) => Ok(pipeline),
            (None, None) => Err("gst_parse_launch failed without an error".to_owned()),
        }
    }

    /// Whether there is an element of this name that can be used.
    pub fn has_element(&'static self, name: &str) -> bool {
        self.parse(name).is_ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Null = 1,
    Ready = 2,
    Paused = 3,
    Playing = 4,
}

/// How far a change of the state has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Failed,
    Done,
    /// Not finished yet
    Async,
}

impl Change {
    fn new(value: c_int) -> Self {
        match value {
            // the last one is for live sources
            1 | 3 => Self::Done,
            2 => Self::Async,
            _ => Self::Failed,
        }
    }
}

/// An element, pipeline, pad or bus. All of them may be used from any thread.
pub struct Object {
    api: &'static Functions,
    ptr: NonNull<c_void>,
}

// SAFETY: GStreamer objects count their references atomically and lock themselves
unsafe impl Send for Object {}
// SAFETY: see above
unsafe impl Sync for Object {}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: the reference is ours
        unsafe { (self.api.gst_object_unref)(self.ptr.as_ptr()) }
    }
}

impl Object {
    /// Takes over a reference.
    fn new(api: &'static Functions, ptr: Ptr) -> Option<Self> {
        Some(Self { api, ptr: NonNull::new(ptr)? })
    }

    /// An element of a pipeline.
    pub fn child(&self, name: &str) -> Option<Self> {
        let name = c_string(name);
        // SAFETY: only pipelines are asked, and the name ends with a zero
        Self::new(self.api, unsafe { (self.api.gst_bin_get_by_name)(self.ptr.as_ptr(), name.as_ptr()) })
    }

    pub fn pad(&self, name: &str) -> Option<Self> {
        let name = c_string(name);
        // SAFETY: only elements are asked, and the name ends with a zero
        Self::new(self.api, unsafe { (self.api.gst_element_get_static_pad)(self.ptr.as_ptr(), name.as_ptr()) })
    }

    pub fn bus(&self) -> Option<Self> {
        // SAFETY: only pipelines are asked
        Self::new(self.api, unsafe { (self.api.gst_pipeline_get_bus)(self.ptr.as_ptr()) })
    }

    pub fn set_state(&self, state: State) -> Change {
        // SAFETY: this is an element
        Change::new(unsafe { (self.api.gst_element_set_state)(self.ptr.as_ptr(), state as c_int) })
    }

    /// Waits until the last change of the state is over.
    pub fn wait_state(&self, limit: Duration) -> Change {
        // SAFETY: this is an element, and the states themselves may be left out
        Change::new(unsafe { (self.api.gst_element_get_state)(self.ptr.as_ptr(), null_mut(), null_mut(), nanoseconds(limit)) })
    }

    /// The position in nanoseconds
    pub fn position(&self) -> Option<u64> {
        let mut position = 0;
        // SAFETY: this is an element
        let is_known = unsafe { (self.api.gst_element_query_position)(self.ptr.as_ptr(), FORMAT_TIME, &mut position) } != 0;
        if is_known { u64::try_from(position).ok() } else { None }
    }

    /// Asks what is before this pad to go to another position.
    pub fn send_seek(&self, flags: c_int, position: i64) -> bool {
        // SAFETY: this is a pad, and it takes over the event
        unsafe {
            let event = (self.api.gst_event_new_seek)(1.0, FORMAT_TIME, flags, SEEK_SET, position, SEEK_NONE, -1);
            !event.is_null() && (self.api.gst_pad_send_event)(self.ptr.as_ptr(), event) != 0
        }
    }

    /// Calls a function for everything that passes this pad until the probe is dropped. `state`
    /// is what the function gets, and stays until it is not called any more.
    pub fn add_probe<T: Send + Sync + 'static>(self, mask: c_uint, function: ProbeFunction<T>, state: T) -> Option<Probe> {
        let has_ended = Arc::new(AtomicBool::new(false));
        let state = Box::into_raw(Box::new(ProbeState { api: self.api, function, state, has_ended: Arc::clone(&has_ended) }));
        // SAFETY: this is a pad. It releases the state when the probe is gone
        let id = unsafe { (self.api.gst_pad_add_probe)(self.ptr.as_ptr(), mask, on_probe::<T>, state.cast(), Some(release::<ProbeState<T>>)) };
        // 0 means that the probe was called and has removed itself
        (id != 0).then_some(Probe { pad: self, id, has_ended })
    }

    /// Calls a function whenever a message arrives at this bus. It must be quick.
    pub fn watch(&self, on_message: Box<dyn Fn(c_int) + Send + Sync>) {
        let state = Box::into_raw(Box::new(on_message));
        // SAFETY: this is a bus. It releases the function when it is gone itself
        unsafe { (self.api.gst_bus_set_sync_handler)(self.ptr.as_ptr(), Some(on_message_c), state.cast(), Some(release::<Box<dyn Fn(c_int) + Send + Sync>>)) }
    }

    /// Waits for a message of these kinds at this bus. Others that are before it are lost.
    pub fn next_message(&self, limit: Duration, kinds: c_int) -> Option<Notice> {
        // SAFETY: this is a bus, and the message now belongs to us
        let message = unsafe { (self.api.gst_bus_timed_pop_filtered)(self.ptr.as_ptr(), nanoseconds(limit), kinds) };
        let message = Mini::new(self.api, message.cast())?;
        // SAFETY: it is a message
        match unsafe { (*message.0.as_ptr().cast::<Message>()).kind } {
            MESSAGE_ERROR => Some(Notice::Error(self.error_text(&message))),
            MESSAGE_EOS => Some(Notice::End),
            _ => Some(Notice::Other),
        }
    }

    fn error_text(&self, message: &Mini) -> String {
        let (mut error, mut debug) = (null_mut(), null_mut());
        // SAFETY: it is an error message, and both texts now belong to us
        unsafe {
            (self.api.gst_message_parse_error)(message.0.as_ptr().cast(), &mut error, &mut debug);
            let mut text = self.api.take_error(error).unwrap_or_else(|| "gstreamer bus error".to_owned());
            if !debug.is_null() {
                text = format!("{text}: {}", CStr::from_ptr(debug).to_string_lossy());
                (self.api.g_free)(debug.cast());
            }
            text
        }
    }

    /// Takes the next buffer from an `appsink`.
    pub fn pull(&self, limit: Duration) -> Option<Sample> {
        // SAFETY: only an appsink is asked, and the sample now belongs to us
        Mini::new(self.api, unsafe { (self.api.gst_app_sink_try_pull_sample)(self.ptr.as_ptr(), nanoseconds(limit)) }).map(Sample)
    }

    /// Whether an `appsink` has nothing more to give.
    pub fn is_finished(&self) -> bool {
        // SAFETY: only an appsink is asked
        unsafe { (self.api.gst_app_sink_is_eos)(self.ptr.as_ptr()) != 0 }
    }
}

/// What a pipeline has to say
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Error(String),
    End,
    Other,
}

/// A message, sample, event or caps
struct Mini(NonNull<c_void>, &'static Functions);

impl Mini {
    fn new(api: &'static Functions, ptr: Ptr) -> Option<Self> {
        Some(Self(NonNull::new(ptr)?, api))
    }
}

impl Drop for Mini {
    fn drop(&mut self) {
        // SAFETY: the reference is ours
        unsafe { (self.1.gst_mini_object_unref)(self.0.as_ptr()) }
    }
}

// SAFETY: they count their references atomically, and those here are only read
unsafe impl Send for Mini {}

pub struct Sample(Mini);

impl Sample {
    /// Lets a function read the data.
    pub fn read<T>(&self, function: impl FnOnce(&[u8]) -> T) -> Result<T, String> {
        let api = self.0.1;
        // SAFETY: the sample keeps its buffer
        let buffer = unsafe { (api.gst_sample_get_buffer)(self.0.0.as_ptr()) };
        if buffer.is_null() {
            return Err("a sample has no buffer".to_owned());
        }
        let mut map = MapInfo {
            memory: null_mut(),
            flags: 0,
            data: null(),
            size: 0,
            max_size: 0,
            user_data: [null_mut(); 4],
            reserved: [null_mut(); 4],
        };
        // SAFETY: the structure has the size GStreamer expects
        if unsafe { (api.gst_buffer_map)(buffer, &mut map, MAP_READ) } == 0 {
            return Err("a buffer cannot be read".to_owned());
        }
        let result = if map.size > MAX_BUFFER {
            Err(format!("a buffer has {} bytes, which is too much", map.size))
        } else if map.data.is_null() {
            Ok(function(&[]))
        } else {
            // SAFETY: the memory is readable until it is unmapped, and others only read it too
            Ok(function(unsafe { std::slice::from_raw_parts(map.data, map.size) }))
        };
        // SAFETY: it was mapped above
        unsafe { (api.gst_buffer_unmap)(buffer, &mut map) };
        result
    }
}

/// A function that is called for what passes a pad; removed when this is dropped.
pub struct Probe {
    pad: Object,
    id: c_ulong,
    /// Whether it has removed itself
    has_ended: Arc<AtomicBool>,
}

impl Drop for Probe {
    fn drop(&mut self) {
        if !self.has_ended.load(Ordering::Acquire) {
            // SAFETY: if it removes itself just now it is not found, which does no harm
            unsafe { (self.pad.api.gst_pad_remove_probe)(self.pad.ptr.as_ptr(), self.id) }
        }
    }
}

pub type ProbeFunction<T> = fn(&T, &mut Passing<'_>) -> Verdict;

struct ProbeState<T> {
    api: &'static Functions,
    function: ProbeFunction<T>,
    state: T,
    has_ended: Arc<AtomicBool>,
}

unsafe extern "C" fn on_probe<T>(_: Ptr, info: *mut ProbeInfo, state: Ptr) -> Verdict {
    // SAFETY: GStreamer passes valid data and the state from `add_probe`, which it has not
    // released yet
    let (info, state) = unsafe { (&mut *info, &*state.cast::<ProbeState<T>>()) };
    if info.data.is_null() {
        return Verdict::Pass;
    }
    let verdict = (state.function)(&state.state, &mut Passing { api: state.api, info });
    if verdict == Verdict::Remove {
        state.has_ended.store(true, Ordering::Release);
    }
    verdict
}

unsafe extern "C" fn on_message_c(_: Ptr, message: *mut Message, state: Ptr) -> c_int {
    // SAFETY: GStreamer passes a valid message and the function from `watch`
    unsafe { (*state.cast::<Box<dyn Fn(c_int) + Send + Sync>>())((*message).kind) };
    1 // the message stays on the bus
}

unsafe extern "C" fn release<T>(state: Ptr) {
    // SAFETY: it was made with `Box::into_raw` and is released only once
    drop(unsafe { Box::from_raw(state.cast::<T>()) });
}

/// What passes a pad at the moment
pub struct Passing<'a> {
    api: &'static Functions,
    info: &'a mut ProbeInfo,
}

/// An event that matters to probes
pub enum Event {
    FlushStart,
    /// The next buffers belong to this part of the film. `time` is where that is in the film,
    /// and both are [`NO_TIME`] if they are unknown
    Segment { start: u64, time: u64 },
    Caps,
    Other,
}

impl Passing<'_> {
    /// `None` if it is a buffer
    pub fn event(&self) -> Option<Event> {
        if self.info.kind & PROBE_EVENT_DOWNSTREAM == 0 {
            return None;
        }
        // SAFETY: the data is an event
        let kind = unsafe { (*self.info.data.cast::<RawEvent>()).kind };
        Some(match kind {
            EVENT_FLUSH_START => Event::FlushStart,
            EVENT_CAPS => Event::Caps,
            EVENT_SEGMENT => {
                let mut segment = null();
                // SAFETY: it is a segment event, which keeps the segment
                let segment = unsafe {
                    (self.api.gst_event_parse_segment)(self.info.data, &mut segment);
                    segment.as_ref()
                };
                match segment.filter(|segment| segment.format == FORMAT_TIME) {
                    Some(segment) => Event::Segment { start: segment.start, time: segment.time },
                    None => Event::Other,
                }
            }
            _ => Event::Other,
        })
    }

    fn buffer(&self) -> Option<&Buffer> {
        // SAFETY: the data is a buffer
        (self.info.kind & PROBE_BUFFER != 0).then(|| unsafe { &*self.info.data.cast::<Buffer>() })
    }

    /// When the buffer is shown
    pub fn shown_at(&self) -> Option<u64> {
        self.buffer().map(|buffer| buffer.pts).filter(|time| *time != NO_TIME)
    }

    /// When the buffer is shown, or else decoded
    pub fn time(&self) -> Option<u64> {
        self.shown_at().or_else(|| self.buffer().map(|buffer| buffer.dts).filter(|time| *time != NO_TIME))
    }

    /// The caps of a caps event
    pub fn caps(&self) -> Option<Caps> {
        let mut caps = null_mut();
        // SAFETY: it is a caps event, which keeps the caps; the copy belongs to us
        let copy = unsafe {
            (self.api.gst_event_parse_caps)(self.info.data, &mut caps);
            if caps.is_null() { null_mut() } else { (self.api.gst_mini_object_copy)(caps) }
        };
        Mini::new(self.api, copy).map(Caps)
    }

    /// Lets a caps event with other caps pass instead of this one. Its number and time stay.
    pub fn replace_caps(&mut self, caps: &Caps) {
        let api = self.api;
        // SAFETY: a temporary event provides the caps as the value the structure needs. The probe
        // info owns one reference: it gets the new event, and the old one is released
        unsafe {
            let Some(source) = Mini::new(api, (api.gst_event_new_caps)(caps.0.0.as_ptr())) else { return };
            let value = (api.gst_structure_get_value)((api.gst_event_get_structure)(source.0.as_ptr()), c"caps".as_ptr());
            let event = (api.gst_mini_object_copy)(self.info.data);
            if event.is_null() || value.is_null() {
                return drop(Mini::new(api, event));
            }
            (api.gst_structure_set_value)((api.gst_event_writable_structure)(event), c"caps".as_ptr(), value);
            drop(Mini::new(api, std::mem::replace(&mut self.info.data, event)));
        }
    }
}

/// Our own copy of what is known about a format
pub struct Caps(Mini);

impl Caps {
    /// Takes over a field from other caps, also that there is none.
    pub fn copy_field(&mut self, name: &CStr, from: &Self) {
        let api = self.0.1;
        // SAFETY: both have at least one structure, and this copy is not shared
        unsafe {
            let own = (api.gst_caps_get_structure)(self.0.0.as_ptr(), 0);
            let other = (api.gst_caps_get_structure)(from.0.0.as_ptr(), 0);
            if own.is_null() || other.is_null() {
                return;
            }
            let value = (api.gst_structure_get_value)(other, name.as_ptr());
            if value.is_null() {
                (api.gst_structure_remove_field)(own, name.as_ptr());
            } else {
                (api.gst_structure_set_value)(own, name.as_ptr(), value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    /// The offsets on 64-bit systems that the Go server uses.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn structures_look_as_in_c() {
        assert_eq!(size_of::<MiniObject>(), 64);
        assert_eq!((offset_of!(Message, kind), offset_of!(RawEvent, kind)), (64, 64));
        assert_eq!((offset_of!(Buffer, pts), offset_of!(Buffer, dts)), (72, 80));
        assert_eq!((offset_of!(Segment, format), offset_of!(Segment, start), offset_of!(Segment, time)), (24, 48, 64));
        assert_eq!((offset_of!(MapInfo, data), offset_of!(MapInfo, size), size_of::<MapInfo>()), (16, 24, 104));
        assert_eq!(offset_of!(ProbeInfo, data), if cfg!(windows) { 8 } else { 16 });
    }
}
