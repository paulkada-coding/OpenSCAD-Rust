// id, empty layer, dpi and scale out of range
import("x.svg", id = "a", layer = "b", dpi = 96);
import("x.svg", id = "");
import("x.svg", layer = "");
import("x.svg", id = 5, dpi = "q");
import("x.dxf", id = "a", scale = 0);
import("x.dxf", scale = -2, dpi = 9);
import("x.svg", dpi = 0);
