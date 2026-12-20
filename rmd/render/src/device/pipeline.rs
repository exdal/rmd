use gir::{PipelineInfo, ShaderInfo};

use crate::error::GpuError;

#[derive(Clone, Copy)]
pub(crate) struct Stage {
    pub(crate) stage: gir::ShaderStage,
    pub(crate) code: &'static [u8],
    pub(crate) reflection: gir::ShaderReflection<'static>,
}

pub(super) fn create(
    driver: &gir::Driver, name: &str, stages: &[Stage], bindless: Option<gir::BindlessSet>,
) -> Result<gir::PipelineId, GpuError> {
    let code = stages
        .iter()
        .map(|stage| read_spirv(stage.code))
        .collect::<Result<Vec<_>, _>>()?;
    let shaders = stages
        .iter()
        .zip(&code)
        .map(|(stage, code)| ShaderInfo::new(stage.stage, code).with_reflection(stage.reflection))
        .collect::<Vec<_>>();
    let id = driver.create_pipeline(&PipelineInfo {
        name: Some(name),
        shaders: &shaders,
        bindless,
        ..Default::default()
    })?;

    Ok(id)
}

fn read_spirv(bytes: &[u8]) -> Result<Vec<u32>, GpuError> {
    let mut cursor = std::io::Cursor::new(bytes);

    ash::util::read_spv(&mut cursor).map_err(|e| GpuError::InvalidShader(e.to_string()))
}
