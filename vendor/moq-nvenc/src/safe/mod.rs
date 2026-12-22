//! Safe wrapper around the raw bindings.
//!
//! Largely unfinished, so you might still have to dip into
//! [`sys`](crate::sys) for the missing functionality.

mod api;
mod buffer;
mod builders;
mod encoder;
mod result;
mod session;

pub use api::LoadError;
pub use buffer::{Bitstream, BitstreamLock, Buffer, BufferLock, EncoderInput, RegisteredResource};
pub use encoder::{Encoder, EncoderInitParams};
pub use result::{EncodeError, ErrorKind};
pub use session::{EncodePictureParams, Session, Submission};

/// Salsa's patch (SALSA.md, item 4): whether the CUDA driver library (`libcuda`) can be loaded, which
/// cudarc's `CudaContext::new` needs (it panics without it).
pub fn cuda_present() -> bool {
	// SAFETY: cudarc's check only tries to dlopen the CUDA driver's library names; loading the
	// NVIDIA driver library runs its initializers, which is sound for driver libraries.
	unsafe { cudarc::driver::sys::is_culib_present() }
}

/// Salsa's patch (SALSA.md, item 6): `len` bytes of device memory in `stream`'s context, zeroed,
/// from `cuMemAlloc`, for registering with NVENC ([`Session::register_cuda_slice`]). cudarc's own
/// `alloc_zeros` takes `cuMemAllocAsync`'s stream-ordered pools where the device has them (an
/// NVIDIA L4 does), and NVENC refuses to register that memory (`NV_ENC_ERR_RESOURCE_REGISTER_FAILED`).
///
/// # Errors
///
/// Whatever binding the context, `cuMemAlloc` or `cuMemsetD8` reports; a failed memset frees the
/// memory first.
pub fn cuda_alloc_zeros(
	stream: &std::sync::Arc<cudarc::driver::CudaStream>,
	len: usize,
) -> Result<cudarc::driver::CudaSlice<u8>, cudarc::driver::DriverError> {
	use cudarc::driver::result;
	stream.context().bind_to_thread()?;
	// SAFETY: the context is current on this thread (bound above), so cuMemAlloc allocates in it.
	let ptr = unsafe { result::malloc_sync(len.max(1)) }?;
	// SAFETY: `ptr` is the allocation just made, of at least `len` bytes; a failed memset frees it
	// before anything else can hold it.
	if let Err(e) = unsafe { result::memset_d8_sync(ptr, 0, len) } {
		// SAFETY: as above; freed once, never used again.
		let _ = unsafe { result::free_sync(ptr) };
		return Err(e);
	}
	// SAFETY: `ptr` owns `len` bytes in `stream`'s context, all zero, so valid `u8`s; ownership moves
	// to the slice, which frees it once when dropped (cuMemFree, or cuMemFreeAsync on a context with
	// memory pools, which also frees cuMemAlloc's memory: checked on an L4 with driver 615.71.09,
	// 200 × 64 MiB allocated and dropped, the free memory back as it was and no error recorded).
	Ok(unsafe { stream.upgrade_device_ptr::<u8>(ptr, len) })
}
