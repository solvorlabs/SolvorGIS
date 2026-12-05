use gdal::vector::Geometry;

/// Repeated spatial predicates against one geometry.
pub struct Prepared<'a> {
    source: &'a Geometry,
    handle: gdal_sys::OGRPreparedGeometryH,
}

impl<'a> Prepared<'a> {
    pub fn new(source: &'a Geometry) -> Self {
        // SAFETY: the source handle is valid and stays alive for the lifetime of the prepared geometry.
        let handle = unsafe { gdal_sys::OGRCreatePreparedGeometry(source.c_geometry()) };
        Self { source, handle }
    }

    pub fn contains(&self, other: &Geometry) -> bool {
        if self.handle.is_null() {
            return self.source.contains(other);
        }
        // SAFETY: both geometry handles are valid for the call.
        unsafe { gdal_sys::OGRPreparedGeometryContains(self.handle, other.c_geometry()) != 0 }
    }

    pub fn intersects(&self, other: &Geometry) -> bool {
        if self.handle.is_null() {
            return self.source.intersects(other);
        }
        // SAFETY: both geometry handles are valid for the call.
        unsafe { gdal_sys::OGRPreparedGeometryIntersects(self.handle, other.c_geometry()) != 0 }
    }
}

impl Drop for Prepared<'_> {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: this handle was created by OGRCreatePreparedGeometry and is owned here.
            unsafe { gdal_sys::OGRDestroyPreparedGeometry(self.handle) }
        }
    }
}
