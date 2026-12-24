// The convex shape does not contain the origin: the sum moves with it.
minkowski() {
    difference() {
        cube(20, center = true);
        cube(10, center = true);
    }
    translate([3, 0, 0]) cylinder(r = 1, h = 2, $fn = 20);
}
