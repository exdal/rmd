mod adapter;
mod bindless;
mod buffer;
mod instance;
mod logical;
mod pipeline;
mod surface;
mod swapchain;
mod texture;

use std::{mem::ManuallyDrop, rc::Rc};

use ash::vk;
use gir::vulkan::{Queue, VulkanContext, VulkanContextInfo, VulkanFeature};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

pub use self::adapter::AdapterInfo;
use self::{
    adapter::{Adapter, Limits},
    instance::Instance,
    logical::LogicalDevice,
};
pub(crate) use self::{
    bindless::BindlessTable,
    buffer::upload_frame,
    pipeline::Stage,
    swapchain::Swapchain,
    texture::{Texture, TextureUpload},
};
use crate::error::GpuError;

pub(crate) const FRAMES_IN_FLIGHT: u32 = 2;

pub struct Device {
    pub adapter: AdapterInfo,
    pub(crate) limits: Limits,
    // uploads the next frame starts after
    pending: Vec<gir::SyncPoint>,
    gir: ManuallyDrop<Gir>,
    vulkan: ManuallyDrop<Vulkan>,
}

struct Gir {
    once: gir::Context,
    driver: gir::Driver,
    context: Rc<VulkanContext>,
}

// fields in drop order
struct Vulkan {
    physical: vk::PhysicalDevice,
    surface: vk::SurfaceKHR,
    logical: LogicalDevice,
    instance: Instance,
}

impl Device {
    pub fn new(window: RawWindowHandle, display: RawDisplayHandle) -> Result<Self, GpuError> {
        let instance = Instance::new(window)?;
        let adapter = Adapter::select(&instance)?;
        let logical = LogicalDevice::new(&instance, &adapter)?;
        let surface = surface::create(&instance, window, display)?;
        let vulkan = Vulkan {
            physical: adapter.handle,
            surface,
            logical,
            instance,
        };
        let gir = Gir::new(&vulkan.instance, &adapter, &vulkan.logical)?;

        Ok(Self {
            adapter: adapter.info,
            limits: adapter.limits,
            pending: Vec::new(),
            gir: ManuallyDrop::new(gir),
            vulkan: ManuallyDrop::new(vulkan),
        })
    }

    pub(crate) fn surface(&self) -> vk::SurfaceKHR {
        self.vulkan.surface
    }

    pub(crate) fn create_surface(
        &self, window: RawWindowHandle, display: RawDisplayHandle,
    ) -> Result<vk::SurfaceKHR, GpuError> {
        surface::create(&self.vulkan.instance, window, display)
    }

    pub(crate) fn destroy_surface(&self, surface: vk::SurfaceKHR) {
        unsafe { self.vulkan.instance.surfaces().destroy_surface(surface, None) };
    }

    pub(crate) fn create_swapchain(
        &self, surface: vk::SurfaceKHR, size: [u32; 2], old: Option<&Swapchain>,
    ) -> Result<Swapchain, GpuError> {
        let vulkan = &*self.vulkan;

        Swapchain::new(
            &vulkan.instance,
            vulkan.physical,
            &vulkan.logical,
            &self.gir.context,
            surface,
            size,
            old,
        )
    }

    pub(crate) fn destroy_swapchain(&self, swapchain: Swapchain) {
        swapchain.destroy(&self.vulkan.logical, &self.gir.context);
    }

    pub(crate) fn create_image(
        &self, extent: vk::Extent2D, format: gir::Format, name: &str,
    ) -> Result<gir::Image, GpuError> {
        texture::allocate_image(&self.gir.driver, extent, format, name)
    }

    pub(crate) fn free_image(&self, image: gir::Image) {
        gir::Allocator::persistent(&self.gir.driver).free_image(image);
    }

    pub(crate) fn create_texture(
        &self, extent: vk::Extent2D, format: gir::Format, name: &str,
    ) -> Result<Texture, GpuError> {
        Texture::new(
            &self.vulkan.logical,
            &self.gir.context,
            &self.gir.driver,
            extent,
            format,
            name,
        )
    }

    pub(crate) fn destroy_texture(&self, texture: Texture) {
        texture.destroy(&self.vulkan.logical, &self.gir.driver);
    }

    pub(crate) fn create_sampler(&self, filter: vk::Filter) -> Result<vk::Sampler, GpuError> {
        texture::create_sampler(&self.vulkan.logical, filter)
    }

    pub(crate) fn destroy_sampler(&self, sampler: vk::Sampler) {
        unsafe { self.vulkan.logical.destroy_sampler(sampler, None) };
    }

    pub(crate) fn create_pipeline(
        &self, name: &str, stages: &[Stage], bindless: Option<&BindlessTable>,
    ) -> Result<gir::PipelineId, GpuError> {
        pipeline::create(&self.gir.driver, name, stages, bindless.map(BindlessTable::set))
    }

    pub(crate) fn destroy_pipeline(&self, pipeline: gir::PipelineId) {
        unsafe { self.gir.driver.destroy_pipeline(pipeline) };
    }

    pub(crate) fn create_bindless_table(&self, count: u32) -> Result<BindlessTable, GpuError> {
        BindlessTable::new(&self.vulkan.logical, count, self.limits.is_update_after_bind)
    }

    pub(crate) fn destroy_bindless_table(&self, table: BindlessTable) {
        table.destroy(&self.vulkan.logical);
    }

    pub(crate) fn write_bindless_table(&self, table: &BindlessTable, infos: &[vk::DescriptorImageInfo]) {
        table.write(&self.vulkan.logical, infos);
    }

    pub(crate) fn create_buffer(
        &self, size: u64, usage: gir::BufferUsage, location: gir::MemoryLocation, name: &str,
    ) -> Result<gir::Buffer, GpuError> {
        let buffer = gir::Allocator::persistent(&self.gir.driver).allocate_buffer(&gir::BufferInfo {
            size,
            usage,
            location,
            name: Some(name),
            ..Default::default()
        })?;

        Ok(buffer)
    }

    pub(crate) fn destroy_buffer(&self, buffer: gir::Buffer) {
        gir::Allocator::persistent(&self.gir.driver).free_buffer(buffer);
    }

    pub(crate) fn upload_textures(&mut self, uploads: &[TextureUpload<'_>]) -> Result<(), GpuError> {
        self.submit_once("texture upload", |module| texture::record_uploads(module, uploads))
    }

    pub(crate) fn upload_buffer(&mut self, buffer: gir::Buffer, writes: &[(u64, &[u8])]) -> Result<(), GpuError> {
        if writes.iter().all(|(_, bytes)| bytes.is_empty()) {
            return Ok(());
        }

        self.submit_once("buffer upload", |module| buffer::record_uploads(module, buffer, writes))
    }

    fn submit_once(
        &mut self, what: &str, record: impl FnOnce(&mut gir::Module<'_>) -> Result<(), GpuError>,
    ) -> Result<(), GpuError> {
        let once = &mut self.gir.once;
        let errors = once.stats().record_errors;
        let mut module = once.begin()?;
        let recorded = record(&mut module);
        let submitted = recorded.and_then(|()| Ok(module.submit()?));
        check_record_errors(once, errors, what);

        let point = submitted?.sync_point;
        match self.pending.iter_mut().find(|held| held.queue == point.queue) {
            Some(held) => held.value = held.value.max(point.value),
            None => self.pending.push(point),
        }

        Ok(())
    }

    pub(crate) fn pending_uploads(&self) -> &[gir::SyncPoint] {
        &self.pending
    }

    pub(crate) fn settle_uploads(&mut self) {
        self.pending.clear();
    }

    pub(crate) fn driver(&self) -> &gir::Driver {
        &self.gir.driver
    }

    pub(crate) fn create_context(&self) -> Result<gir::Context, GpuError> {
        Ok(gir::Context::new(&self.gir.driver)?)
    }

    pub(crate) fn wait_idle(&self) -> Result<(), GpuError> {
        self.gir.context.wait_idle()?;

        Ok(())
    }

    pub(crate) fn wait(&self, point: gir::SyncPoint) -> Result<(), GpuError> {
        self.gir.driver.wait(point, gir::WAIT_FOREVER)?;

        Ok(())
    }

    pub(crate) fn wait_submitted(&self) -> Result<(), GpuError> {
        self.wait(self.gir.driver.last_sync_point(gir::Domain::GRAPHICS))
    }
}

impl Gir {
    fn new(instance: &Instance, adapter: &Adapter, logical: &LogicalDevice) -> Result<Self, GpuError> {
        // what LogicalDevice enables for the version
        let mut features = VulkanFeature::empty();
        let mut rendering = gir::ExecutionModel::RENDER_PASS;
        if adapter.api_version >= vk::API_VERSION_1_2 {
            features |= VulkanFeature::TIMELINE_SEMAPHORE;
        }

        if adapter.api_version >= vk::API_VERSION_1_3 {
            features |= VulkanFeature::SYNCHRONIZATION_2;
            rendering = gir::ExecutionModel::DYNAMIC_RENDERING;
        }

        if instance.has_debug_utils() {
            features |= VulkanFeature::DEBUG_UTILS;
        }

        let info = VulkanContextInfo {
            instance: instance.handle(),
            physical_device: adapter.handle,
            device: logical.handle(),
            get_instance_proc_addr: instance.entry().static_fn().get_instance_proc_addr,
            graphics: Queue {
                queue: unsafe { logical.get_device_queue(adapter.graphics_family, 0) },
                family: adapter.graphics_family,
            },
            compute: None,
            transfer: None,
            features,
            execution_model: rendering | gir::ExecutionModel::DESCRIPTOR_SETS | gir::ExecutionModel::BINDLESS,
            frames_in_flight: FRAMES_IN_FLIGHT,
        };
        let context = unsafe { VulkanContext::new(&info) }?;
        let driver = context.driver();
        let once = gir::Context::new(&driver)?;

        Ok(Self { once, driver, context })
    }

    fn shut_down(self) -> bool {
        let _ = self.context.wait_idle();
        drop(self.once);
        drop(self.driver);

        Rc::try_unwrap(self.context).is_ok()
    }
}

impl Drop for Vulkan {
    fn drop(&mut self) {
        unsafe { self.instance.surfaces().destroy_surface(self.surface, None) };
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let gir = unsafe { ManuallyDrop::take(&mut self.gir) };
        let vulkan = unsafe { ManuallyDrop::take(&mut self.vulkan) };
        if gir.shut_down() {
            drop(vulkan);
        } else {
            log::error!("gir is still in use as the device goes away, leaking the device");
            std::mem::forget(vulkan);
        }
    }
}

pub(crate) fn check_record_errors(context: &gir::Context, before: u64, what: &str) {
    let errors = context.stats().record_errors.saturating_sub(before);
    if errors > 0 {
        log::error!("gir: {what} had {errors} recording errors");
        debug_assert!(errors == 0, "gir: {what} had {errors} recording errors");
    }
}
