use ash::vk::{self, Handle};

use super::logical::LogicalDevice;
use crate::error::GpuError;

#[derive(Clone, Copy)]
pub(crate) struct BindlessTable {
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    count: u32,
}

impl BindlessTable {
    pub(super) fn new(logical: &LogicalDevice, count: u32, is_update_after_bind: bool) -> Result<Self, GpuError> {
        let binding = vk::DescriptorSetLayoutBinding::default()
            .binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(count)
            .stage_flags(vk::ShaderStageFlags::FRAGMENT | vk::ShaderStageFlags::COMPUTE);
        let bindings = [binding];
        let (binding_flags, layout_flags, pool_flags) = match is_update_after_bind {
            true => (
                vk::DescriptorBindingFlags::UPDATE_AFTER_BIND,
                vk::DescriptorSetLayoutCreateFlags::UPDATE_AFTER_BIND_POOL,
                vk::DescriptorPoolCreateFlags::UPDATE_AFTER_BIND,
            ),
            false => Default::default(),
        };
        let binding_flags = [binding_flags];
        let mut binding_flags_info =
            vk::DescriptorSetLayoutBindingFlagsCreateInfo::default().binding_flags(&binding_flags);
        let layout_info = vk::DescriptorSetLayoutCreateInfo::default()
            .flags(layout_flags)
            .bindings(&bindings)
            .push_next(&mut binding_flags_info);
        let layout = unsafe { logical.create_descriptor_set_layout(&layout_info, None) }?;

        let mut table = Self {
            layout,
            pool: vk::DescriptorPool::null(),
            set: vk::DescriptorSet::null(),
            count,
        };
        table
            .allocate(logical, pool_flags)
            .inspect_err(|_| table.destroy(logical))?;

        Ok(table)
    }

    pub(super) fn destroy(self, logical: &LogicalDevice) {
        unsafe {
            logical.destroy_descriptor_pool(self.pool, None);
            logical.destroy_descriptor_set_layout(self.layout, None);
        }
    }

    pub(super) fn write(&self, logical: &LogicalDevice, infos: &[vk::DescriptorImageInfo]) {
        let write = vk::WriteDescriptorSet::default()
            .dst_set(self.set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(infos);

        unsafe { logical.update_descriptor_sets(std::slice::from_ref(&write), &[]) }
    }

    pub(super) fn set(&self) -> gir::BindlessSet {
        gir::BindlessSet {
            set: 1,
            layout: self.layout.as_raw(),
            handle: self.set.as_raw(),
        }
    }

    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    fn allocate(&mut self, logical: &LogicalDevice, flags: vk::DescriptorPoolCreateFlags) -> Result<(), GpuError> {
        let pool_size = vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(self.count);
        let pool_sizes = [pool_size];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .flags(flags)
            .max_sets(1)
            .pool_sizes(&pool_sizes);
        self.pool = unsafe { logical.create_descriptor_pool(&pool_info, None) }?;

        let layouts = [self.layout];
        let allocate_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.pool)
            .set_layouts(&layouts);
        let sets = unsafe { logical.allocate_descriptor_sets(&allocate_info) }?;
        self.set = sets.first().copied().ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;

        Ok(())
    }
}
