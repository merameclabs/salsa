# moq-nvenc 0.1.2, with safe entry points for the GPU encode broker

This is moq-nvenc 0.1.2 from crates.io (MIT, the Media-over-QUIC project's fork of
`nvidia-video-codec-sdk`), vendored and used through `[patch.crates-io]` in the
workspace's `Cargo.toml`. It always `dlopen`s NVIDIA's driver (`libnvidia-encode.so.1`, and
`libcuda` through cudarc), so it builds anywhere and needs no CUDA toolkit or driver to build.

Salsa's crates forbid `unsafe`; the broker (`crates/salsa-broker`) reaches NVENC only through
these safe functions, each of which says in its comment why it is sound. They are the only
changes; every other file is as published, `.cargo_vcs_info.json` and `Cargo.lock` included (`Cargo.toml.orig`
is left out).

1. **`EncoderInitParams::config(&mut self, config: NV_ENC_CONFIG) -> &mut Self`**
   (`src/safe/encoder.rs`): the safe form of the stock `unsafe fn encode_config`. It sets
   `config.version = NV_ENC_CONFIG_VER`, nulls every pointer NVENC can read from the config, and
   then does what `encode_config` does. The pointers it nulls: `NV_ENC_CONFIG`'s reserved
   pointers, and those of the codec config that the params' `encodeGUID` selects in the
   `encodeCodecConfig` union (H.264's and HEVC's reserved pointers; AV1's `tileWidths`,
   `tileHeights`, `filmGrainParams` and reserved pointers). `rcParams` holds none. For any other
   codec the union is reset to zeros. It nulls only the selected variant's: AV1's real pointers
   overlap H.264's data in the union, so nulling "every codec config's" pointers would overwrite
   the H.264 config the caller wrote.
2. **`Session::register_cuda_slice(&self, pitch: u32, slice: CudaSlice<u8>) ->
   Result<RegisteredResource<CudaSlice<u8>>, EncodeError>`** (`src/safe/buffer.rs`): registers
   cudarc device memory as an input (`NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR`) and maps it. It
   refuses (`InvalidParam`) a session whose input isn't a 4-byte packed RGB format, a pitch that
   isn't a multiple of 4 or is under the width × 4, a slice shorter than `pitch` × the height, and
   a slice of another CUDA context than the encoder's: every byte
   NVENC reads lies in the slice, which the resource owns. And
   **`RegisteredResource::<CudaSlice<u8>>::slice_mut(&mut self) -> CudaViewMut<'_, u8>`**, for
   writing and zeroing the memory between encodes (cudarc's `memcpy_htod`, `memset_zeros`): a
   view, never the `CudaSlice`, so safe code can't replace or free memory NVENC has mapped; while
   a `Submission` holds the resource, nothing can borrow it.
3. **`RegisteredResource::<CudaSlice<u8>>::into_slice(self) -> Result<CudaSlice<u8>,
   EncodeError>`** (`src/safe/buffer.rs`): unmaps and unregisters it, then returns the slice, for
   the broker's surface pool. If either step fails it returns the error and leaks the slice, as
   `Drop` does: NVENC may still refer to it.
4. **`pub fn cuda_present() -> bool`** (`src/safe/mod.rs`): whether cudarc can load `libcuda`,
   through its `unsafe fn is_culib_present()`. cudarc's `CudaContext::new` panics without it, so
   the broker checks first and says `Unavailable` instead.
5. **`Encoder::get_encode_caps(&self, encode_guid: GUID, caps: NV_ENC_CAPS) -> Result<i32,
   EncodeError>`** (`src/safe/encoder.rs`): one of NVENC's capabilities, through
   `NvEncGetEncodeCaps`, whose only pointers are to locals. The stock crate loads the entry point
   but has no safe call for it; the broker needs NVENC's minimum sides (its surfaces are padded to
   them) and whether it has temporal SVC (the watch rung's two layers).
6. **`pub fn cuda_alloc_zeros(stream: &Arc<CudaStream>, len: usize) -> Result<CudaSlice<u8>,
   DriverError>`** (`src/safe/mod.rs`): zeroed device memory from `cuMemAlloc`, for
   `register_cuda_slice`. cudarc's `alloc_zeros` uses `cuMemAllocAsync`'s stream-ordered pools
   where the device supports them, and NVENC refuses to register that memory
   (`NV_ENC_ERR_RESOURCE_REGISTER_FAILED`, seen on an NVIDIA L4 with driver 615.71.09; memory from
   `cuMemAlloc` registers). The slice frees it when dropped, as cudarc's own slices do; on a context
   with memory pools that is `cuMemFreeAsync`, which frees `cuMemAlloc`'s memory too (checked on
   the L4).

Drop this directory, and the patch entry, once a released moq-nvenc offers these safely.
