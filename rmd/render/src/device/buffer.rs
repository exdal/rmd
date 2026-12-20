use gir::{Access, BufferCopy, Domain};

use crate::error::GpuError;

pub(super) fn record_uploads(
    module: &mut gir::Module<'_>, target: gir::Buffer, writes: &[(u64, &[u8])],
) -> Result<(), GpuError> {
    let total = writes.iter().map(|(_, bytes)| bytes.len()).sum::<usize>();
    let staging = module.frame_allocator().allocate_buffer(&gir::BufferInfo {
        size: total as u64,
        usage: gir::BufferUsage::TRANSFER_SRC,
        location: gir::MemoryLocation::CPU_TO_GPU,
        name: Some("buffer upload staging"),
        ..Default::default()
    })?;
    let mapped = staging.mapped_ptr().ok_or(gir::Error::NotMapped)?;
    let staged = unsafe { std::slice::from_raw_parts_mut(mapped.as_ptr(), total) };
    let source = module.import_buffer(&staging, Access::HOST_WRITE);
    let destination = module.import_buffer(
        &target,
        Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
    );

    let mut offset = 0;
    for (target_offset, bytes) in writes.iter().filter(|(_, bytes)| !bytes.is_empty()) {
        staged[offset..][..bytes.len()].copy_from_slice(bytes);
        module.copy_buffer_region(
            source,
            destination,
            &BufferCopy::new(offset as u64, *target_offset, bytes.len() as u64),
        );

        offset += bytes.len();
    }

    module.export(
        destination,
        Access::COMPUTE_READ | Access::VERTEX_READ | Access::FRAGMENT_READ,
        Domain::GRAPHICS,
    );

    Ok(())
}

pub(crate) fn upload_frame<T: Copy>(
    module: &mut gir::Module<'_>, usage: gir::BufferUsage, data: &[T],
) -> gir::Result<gir::ValueId> {
    let buffer = module.frame_allocator().upload(usage, data)?;

    Ok(module.import_buffer(&buffer, Access::HOST_WRITE))
}
