use std::rc::Rc;

use ash::vk;

use super::logical::LogicalDevice;
use crate::error::GpuError;

pub(crate) struct BindlessTable {
    layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    count: u32,
    logical: Rc<LogicalDevice>,
}

impl BindlessTable {
    pub(super) fn new(logical: &Rc<LogicalDevice>, count: u32, is_update_after_bind: bool) -> Result<Self, GpuError> {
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

        // owns what exists so far, so every early return cleans up
        let mut table = Self {
            layout,
            pool: vk::DescriptorPool::null(),
            set: vk::DescriptorSet::null(),
            count,
            logical: Rc::clone(logical),
        };

        let pool_size = vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .descriptor_count(count);
        let pool_sizes = [pool_size];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .flags(pool_flags)
            .max_sets(1)
            .pool_sizes(&pool_sizes);
        table.pool = unsafe { logical.create_descriptor_pool(&pool_info, None) }?;

        let layouts = [layout];
        let allocate_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(table.pool)
            .set_layouts(&layouts);
        let sets = unsafe { logical.allocate_descriptor_sets(&allocate_info) }?;
        table.set = sets.first().copied().ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;

        Ok(table)
    }

    pub(crate) fn count(&self) -> u32 {
        self.count
    }

    pub(crate) fn write(&self, infos: &[vk::DescriptorImageInfo]) {
        let write = vk::WriteDescriptorSet::default()
            .dst_set(self.set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(infos);

        unsafe { self.logical.update_descriptor_sets(std::slice::from_ref(&write), &[]) }
    }
}

impl Drop for BindlessTable {
    fn drop(&mut self) {
        unsafe {
            self.logical.destroy_descriptor_pool(self.pool, None);
            self.logical.destroy_descriptor_set_layout(self.layout, None);
        }
    }
}
