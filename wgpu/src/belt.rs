//! wgpu's `StagingBelt` (`wgpu::util::belt` in 31.0.1), with one change for
//! WebKit's WebGPU: see [`StagingBelt::allocate`].
use concurrent_queue::ConcurrentQueue;
use std::fmt;
use std::sync::Arc;
use wgpu::{
    Buffer, BufferAddress, BufferDescriptor, BufferSize, BufferSlice, BufferUsages, BufferViewMut,
    COPY_BUFFER_ALIGNMENT, CommandEncoder, Device, Features, MAP_ALIGNMENT, MapMode,
    util::align_to,
};

/// Efficiently performs many buffer writes by sharing and reusing temporary buffers.
///
/// Internally it uses a ring-buffer of staging buffers that are sub-allocated.
/// Its advantage over [`Queue::write_buffer_with()`] is that the individual allocations
/// are cheaper; `StagingBelt` is most useful when you are writing very many small pieces
/// of data. It can be understood as a sort of arena allocator.
///
/// Using a staging belt is slightly complicated, and generally goes as follows:
/// 1. Use [`StagingBelt::write_buffer()`] or [`StagingBelt::allocate()`] to allocate
///    buffer slices, then write your data to them.
/// 2. Call [`StagingBelt::finish()`].
/// 3. Submit all command encoders that were used in step 1.
/// 4. Call [`StagingBelt::recall()`].
///
/// Alternatively, steps 2 and 4 can be combined into a single call to
/// [`StagingBelt::finish_and_recall_on_submit()`], which schedules the re-map
/// automatically when the encoder is submitted, so no explicit `recall()` is needed.
///
/// [`Queue::write_buffer_with()`]: wgpu::Queue::write_buffer_with
pub struct StagingBelt {
    device: Device,
    chunk_size: BufferAddress,
    /// User-specified [`BufferUsages`] used to create the chunk buffers are created.
    ///
    /// [`new`](Self::new) guarantees that this always contains
    /// [`MAP_WRITE`](BufferUsages::MAP_WRITE).
    buffer_usages: BufferUsages,
    /// Chunks into which we are accumulating data to be transferred.
    active_chunks: Vec<Chunk>,
    /// Chunks that have scheduled transfers already; they are unmapped and some
    /// command encoder has one or more commands with them as source.
    closed_chunks: Vec<Chunk>,
    /// Chunks that are back from the GPU and ready to be mapped for write and put
    /// into `active_chunks`.
    free_chunks: Vec<Chunk>,
    /// When closed chunks are mapped again, the map callback sends them here.
    /// Free chunks are retrieved from this to be put on `self.free_chunks`.
    queue: Arc<ConcurrentQueue<Chunk>>,
    /// Whether the belt has grown since last recall.
    grew_since_recall: bool,
}

impl StagingBelt {
    /// Create a new staging belt.
    ///
    /// The `chunk_size` is the unit of internal buffer allocation; writes will be
    /// sub-allocated within each chunk. Therefore, for optimal use of memory, the
    /// chunk size should be:
    ///
    /// * larger than the largest single [`StagingBelt::write_buffer()`] operation;
    /// * 1-4 times less than the total amount of data uploaded per submission
    ///   (per [`StagingBelt::finish()`]); and
    /// * bigger is better, within these bounds.
    ///
    /// The buffers returned by this [`StagingBelt`] will be have the buffer usages
    /// [`COPY_SRC | MAP_WRITE`](wgpu::BufferUsages)
    pub fn new(device: Device, chunk_size: BufferAddress) -> Self {
        Self::new_with_buffer_usages(device, chunk_size, BufferUsages::COPY_SRC)
    }

    /// Create a new staging belt.
    ///
    /// The `chunk_size` is the unit of internal buffer allocation; writes will be
    /// sub-allocated within each chunk. Therefore, for optimal use of memory, the
    /// chunk size should be:
    ///
    /// * larger than the largest single [`StagingBelt::write_buffer()`] operation;
    /// * 1-4 times less than the total amount of data uploaded per submission
    ///   (per [`StagingBelt::finish()`]); and
    /// * bigger is better, within these bounds.
    ///
    /// `buffer_usages` specifies the [`BufferUsages`] the staging buffers
    /// will be created with. [`MAP_WRITE`](BufferUsages::MAP_WRITE) will be added
    /// automatically. The method will panic if the combination of usages is not
    /// supported. Because [`MAP_WRITE`](BufferUsages::MAP_WRITE) is implied, the allowed usages
    /// depends on if [`Features::MAPPABLE_PRIMARY_BUFFERS`] is enabled.
    /// - If enabled: any usage is valid.
    /// - If disabled: only [`COPY_SRC`](BufferUsages::COPY_SRC) can be used.
    #[track_caller]
    pub fn new_with_buffer_usages(
        device: Device,
        chunk_size: BufferAddress,
        mut buffer_usages: BufferUsages,
    ) -> Self {
        // make sure anything other than MAP_WRITE | COPY_SRC is only allowed with MAPPABLE_PRIMARY_BUFFERS.
        let extra_usages =
            buffer_usages.difference(BufferUsages::MAP_WRITE | BufferUsages::COPY_SRC);
        if !extra_usages.is_empty()
            && !device
                .features()
                .contains(Features::MAPPABLE_PRIMARY_BUFFERS)
        {
            panic!(
                "Only BufferUsages::COPY_SRC may be used when Features::MAPPABLE_PRIMARY_BUFFERS is not enabled. Specified buffer usages: {buffer_usages:?}"
            );
        }
        // always set MAP_WRITE
        buffer_usages.insert(BufferUsages::MAP_WRITE);

        StagingBelt {
            device,
            chunk_size,
            buffer_usages,
            active_chunks: Vec::new(),
            closed_chunks: Vec::new(),
            free_chunks: Vec::new(),
            queue: Arc::new(ConcurrentQueue::unbounded()),
            grew_since_recall: false,
        }
    }

    /// Allocate a staging belt slice of `size` to be copied into the `target` buffer
    /// at the specified offset.
    ///
    /// `offset` and `size` must be multiples of [`COPY_BUFFER_ALIGNMENT`]
    /// (as is required by the underlying buffer operations).
    ///
    /// The upload will be placed into the provided command encoder. This encoder
    /// must be submitted after [`StagingBelt::finish()`] is called and before
    /// [`StagingBelt::recall()`] is called.
    ///
    /// If the `size` is greater than the size of any free internal buffer, a new buffer
    /// will be allocated for it. Therefore, the `chunk_size` passed to [`StagingBelt::new()`]
    /// should ideally be larger than every such size.
    #[track_caller]
    pub fn write_buffer(
        &mut self,
        encoder: &mut CommandEncoder,
        target: &Buffer,
        offset: BufferAddress,
        size: BufferSize,
    ) -> BufferViewMut {
        // Asserting this explicitly gives a usefully more specific, and more prompt, error than
        // leaving it to regular API validation.
        // We check only `offset`, not `size`, because `self.allocate()` will check the size.
        assert!(
            offset.is_multiple_of(COPY_BUFFER_ALIGNMENT),
            "StagingBelt::write_buffer() offset {offset} must be a multiple of `COPY_BUFFER_ALIGNMENT`"
        );

        let slice_of_belt = self.allocate(
            size,
            const { BufferSize::new(COPY_BUFFER_ALIGNMENT).unwrap() },
        );
        encoder.copy_buffer_to_buffer(
            slice_of_belt.buffer(),
            slice_of_belt.offset(),
            target,
            offset,
            size.get(),
        );
        slice_of_belt
            .get_mapped_range_mut()
            .expect("Failed to get mapped range for staging belt buffer")
    }

    /// Allocate a staging belt slice with the given `size` and `alignment` and return it.
    ///
    /// `size` must be a multiple of [`COPY_BUFFER_ALIGNMENT`]
    /// (as is required by the underlying buffer operations).
    ///
    /// To use this slice, call [`BufferSlice::get_mapped_range_mut()`] and write your data into
    /// that [`BufferViewMut`].
    /// (The view must be dropped before [`StagingBelt::finish()`] is called.)
    ///
    /// You can then record your own GPU commands to perform with the slice,
    /// such as copying it to a texture (whereas
    /// [`StagingBelt::write_buffer()`] can only write to other buffers).
    /// All commands involving this slice must be submitted after
    /// [`StagingBelt::finish()`] is called and before [`StagingBelt::recall()`] is called.
    ///
    /// If the `size` is greater than the space available in any free internal buffer, a new buffer
    /// will be allocated for it. Therefore, the `chunk_size` passed to [`StagingBelt::new()`]
    /// should ideally be larger than every such size.
    ///
    /// The chosen slice will be positioned within the buffer at a multiple of `alignment`,
    /// which may be used to meet alignment requirements for the operation you wish to perform
    /// with the slice. This does not necessarily affect the alignment of the [`BufferViewMut`].
    #[track_caller]
    pub fn allocate(&mut self, size: BufferSize, alignment: BufferSize) -> BufferSlice<'_> {
        assert!(
            size.get().is_multiple_of(COPY_BUFFER_ALIGNMENT),
            "StagingBelt allocation size {size} must be a multiple of `COPY_BUFFER_ALIGNMENT`"
        );
        assert!(
            alignment.is_power_of_two(),
            "alignment must be a power of two, not {alignment}"
        );
        // At minimum, we must have alignment sufficient to map the buffer.
        let alignment = alignment.get().max(MAP_ALIGNMENT);

        // WebKit rejects two copies encoded against the same still-mapped
        // source (gfx-rs/wgpu#10460). On the web, each allocation keeps its
        // own chunk mapped through `finish`, as the API promises.
        let active = if cfg!(target_arch = "wasm32") {
            None
        } else {
            self.active_chunks
                .iter()
                .position(|chunk| chunk.can_allocate(size, alignment))
        };

        let mut chunk = if let Some(index) = active {
            self.active_chunks.swap_remove(index)
        } else {
            self.receive_chunks(); // ensure self.free_chunks is up to date

            if let Some(index) = self
                .free_chunks
                .iter()
                .position(|chunk| chunk.can_allocate(size, alignment))
            {
                self.free_chunks.swap_remove(index)
            } else {
                self.grew_since_recall = true;
                let capacity = self.chunk_size.max(size.get());

                // Completed chunks are still reused on the web. Small requests
                // take a power-of-two size class rather than a whole chunk.
                #[cfg(target_arch = "wasm32")]
                let capacity = size
                    .get()
                    .checked_next_power_of_two()
                    .unwrap_or(capacity)
                    .min(capacity);

                Chunk {
                    buffer: self.device.create_buffer(&BufferDescriptor {
                        label: Some("iced_wgpu staging belt buffer"),
                        size: capacity,
                        usage: self.buffer_usages,
                        mapped_at_creation: true,
                    }),
                    offset: 0,
                    used_since_recall: false,
                }
            }
        };

        let allocation_offset = chunk.allocate(size, alignment);
        chunk.used_since_recall = true;

        self.active_chunks.push(chunk);
        let chunk = self.active_chunks.last().unwrap();

        chunk
            .buffer
            .slice(allocation_offset..allocation_offset + size.get())
    }

    /// Prepare currently mapped buffers for use in a submission.
    ///
    /// This must be called before the command encoder(s) provided to
    /// [`StagingBelt::write_buffer()`] are submitted.
    ///
    /// At this point, all the partially used staging buffers are closed (cannot be used for
    /// further writes) until after [`StagingBelt::recall()`] is called *and* the GPU is done
    /// copying the data from them.
    pub fn finish(&mut self) {
        for chunk in self.active_chunks.drain(..) {
            chunk.buffer.unmap();
            self.closed_chunks.push(chunk);
        }
    }

    /// Recall all of the closed buffers back to be reused.
    ///
    /// This must only be called after the command encoder(s) provided to
    /// [`StagingBelt::write_buffer()`] are submitted. Additional calls are harmless.
    /// Not calling this as soon as possible may result in increased buffer memory usage.
    pub fn recall(&mut self) {
        self.receive_chunks();

        for chunk in self.closed_chunks.drain(..) {
            let queue = self.queue.clone();
            chunk
                .buffer
                .clone()
                .slice(..)
                .map_async(MapMode::Write, move |_| {
                    let _ = queue.push(chunk);
                });
        }
    }

    /// Convenience for [`StagingBelt::finish()`] followed by a deferred
    /// [`StagingBelt::recall()`] that runs automatically when `encoder`'s command
    /// buffer is submitted.
    ///
    /// After calling this method, the staging belt's internal buffers will be
    /// re-mapped for write once the submission completes, without requiring an
    /// explicit call to [`StagingBelt::recall()`].
    ///
    /// Like [`StagingBelt::recall()`], this method does not block.
    ///
    /// # Important
    ///
    /// `encoder` must be finished (via [`CommandEncoder::finish()`]) and the
    /// resulting [`CommandBuffer`] must be submitted to the [`Queue`] **before**
    /// the next call that needs free staging-belt chunks. If the encoder is
    /// never submitted, the belt's closed chunks will not be returned and the
    /// belt will allocate new buffers indefinitely.
    ///
    /// [`CommandBuffer`]: wgpu::CommandBuffer
    /// [`Queue`]: wgpu::Queue
    #[allow(dead_code, reason = "used with the image feature")]
    pub fn finish_and_recall_on_submit(&mut self, encoder: &CommandEncoder) {
        self.finish();
        self.receive_chunks();

        for chunk in self.closed_chunks.drain(..) {
            let queue = self.queue.clone();
            let buffer = chunk.buffer.clone();
            encoder.map_buffer_on_submit(&buffer, MapMode::Write, .., move |_| {
                let _ = queue.push(chunk);
            });
        }
    }

    /// Move all chunks that the GPU is done with (and are now mapped again)
    /// from `self.queue` to `self.free_chunks`.
    fn receive_chunks(&mut self) {
        while let Ok(mut chunk) = self.queue.pop() {
            chunk.offset = 0;
            self.free_chunks.push(chunk);
        }
    }

    /// Discard all free chunks that have not been used since the last
    /// [`StagingBelt::recall()`] back to the device and unmap their buffers.
    #[allow(dead_code, reason = "used with the image feature")]
    pub fn discard_free_chunks(&mut self) {
        self.receive_chunks();
        self.free_chunks.retain_mut(|chunk| {
            if !self.grew_since_recall || chunk.used_since_recall {
                chunk.used_since_recall = false;
                true
            } else {
                chunk.buffer.unmap();
                false
            }
        });
        self.grew_since_recall = false;
    }
}

impl fmt::Debug for StagingBelt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            device,
            chunk_size,
            buffer_usages,
            active_chunks,
            closed_chunks,
            free_chunks,
            queue: _,
            grew_since_recall: _,
        } = self;
        f.debug_struct("StagingBelt")
            .field("device", device)
            .field("chunk_size", chunk_size)
            .field("buffer_usages", buffer_usages)
            .field("active_chunks", &active_chunks.len())
            .field("closed_chunks", &closed_chunks.len())
            .field("free_chunks", &free_chunks.len())
            .finish_non_exhaustive()
    }
}

struct Chunk {
    buffer: Buffer,
    offset: BufferAddress,
    used_since_recall: bool,
}

impl Chunk {
    fn can_allocate(&self, size: BufferSize, alignment: BufferAddress) -> bool {
        let alloc_start = align_to(self.offset, alignment);
        let alloc_end = alloc_start + size.get();

        alloc_end <= self.buffer.size()
    }

    fn allocate(&mut self, size: BufferSize, alignment: BufferAddress) -> BufferAddress {
        let alloc_start = align_to(self.offset, alignment);
        let alloc_end = alloc_start + size.get();

        assert!(alloc_end <= self.buffer.size());
        self.offset = alloc_end;
        alloc_start
    }
}
