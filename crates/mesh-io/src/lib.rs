//! Import and export of mesh file formats.

pub mod number;
pub mod off;
pub mod stl;
pub mod threemf;
pub mod zip;

pub use number::format_shortest;
pub use off::{
    OffError, OffPolygons, read_off, read_off_file, read_off_polygons, write_off, write_off_file,
};
pub use stl::{
    StlError, StlFormat, read_stl, read_stl_file, read_stl_soup, write_stl, write_stl_file,
};
pub use threemf::{
    Rgb8, ThreeMfError, ThreeMfModel, ThreeMfOptions, read_3mf, read_3mf_file, read_3mf_model,
    rgb8, write_3mf, write_3mf_file,
};
