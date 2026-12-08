use crate::{DevelopedSource, Error};

impl DevelopedSource {
    /// A native row segment of unhealed, pre-inversion AP1 light, indexed relative to
    /// the developed active area. Each reader borrows the immutable source independently.
    pub fn read_transmission_row(
        &self,
        [x, y]: [u32; 2],
        out: &mut [[f32; 3]],
    ) -> Result<(), Error> {
        let area = self.area();
        if y >= area.height || x > area.width || out.len() > (area.width - x) as usize {
            return Err(Error::InvalidParameter("row outside transmission image"));
        }
        let camera = self.camera_image()?;
        let matrix = self.camera_to_ap1();
        for (i, p) in out.iter_mut().enumerate() {
            *p = (matrix * camera.pixel(area.x + x + i as u32, area.y + y)?)
                .as_vec3()
                .to_array();
        }
        Ok(())
    }
}
