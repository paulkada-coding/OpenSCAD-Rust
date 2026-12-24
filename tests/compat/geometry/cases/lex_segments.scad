// how the edges of the profile are divided: segments, $fn, $fs, $fa; with ties
linear_extrude(height = 4, segments = 11) circle(5, $fn = 8);
translate([20, 0]) linear_extrude(height = 4, scale = [1, 2], $fn = 17) square([10, 4]);
translate([40, 0]) linear_extrude(height = 4, scale = [2, 1], $fs = 0.7) circle(4, $fn = 6);
translate([60, 0]) linear_extrude(height = 4, twist = 30, segments = 15) polygon([[0, 0], [3, 0], [3, 1], [1, 1], [1, 2], [0, 2]]);
translate([80, 0]) linear_extrude(height = 4, scale = [0.5, 2], $fa = 30) difference() {
    square(9);
    translate([3, 3]) square(4);
}
