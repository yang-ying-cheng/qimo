//! Every integration test gets its own directory, removed on drop.
use crate::store::DbResult;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) struct Scratch(pub(crate) PathBuf);

pub(crate) fn icon_png(size: u32, shade: u8) -> DbResult<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let mut bytes = Vec::new();
    let mut writer = png::Encoder::new(&mut bytes, size, size).write_header()?;
    writer.write_image_data(&vec![shade; (size * size) as usize])?;
    writer.finish()?;
    Ok(STANDARD.encode(bytes))
}

impl Scratch {
    pub(crate) fn new(name: &str) -> DbResult<Self> {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let path = std::env::temp_dir().join(format!("qimo-{name}-{}-{stamp}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
