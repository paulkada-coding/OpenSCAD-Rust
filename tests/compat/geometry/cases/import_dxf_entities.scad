// lines, polylines (bulge ignored), circle, arc, ellipse, block; coordinates snap to 1/1024
linear_extrude(2) import("data/clean.dxf");
translate([0, 50]) linear_extrude(2) import("data/drawing.dxf", $fn = 12, layer = "0");
