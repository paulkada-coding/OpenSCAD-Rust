// Desk organizer: a tray for small things with a honeycomb front, and two cups for pens.

/* [Tray] */
// Outside width
width = 120;        // [80:5:200]
// Outside depth
depth = 70;         // [50:5:120]
// Height of the walls
height = 45;        // [20:5:80]
wall = 2.4;         // [1.2:0.4:4]
corner = 8;         // [2:1:15]

/* [Pens] */
cup_diameter = 34;  // [20:1:45]
cup_height = 85;    // [50:5:120]

/* [Honeycomb] */
honeycomb = true;
cell = 9;           // [5:1:15]

/* [Colors] */
tray_color = "Gainsboro";
cup_color = "Tomato";

$fn = 64;

module rounded(size, r)
    offset(r) offset(-r) square(size);

module cells(size) {
    step = cell + wall;
    rows = floor((size[1] - cell) / (step * sin(60)));
    columns = floor((size[0] - 1.5 * cell) / step);
    translate([(size[0] - (columns - 0.5) * step) / 2, (size[1] - (rows - 1) * step * sin(60)) / 2])
        for (row = [0 : rows - 1], column = [0 : columns - 1])
            translate([(column + (row % 2) / 2) * step, row * step * sin(60)])
                rotate(30) circle(d = cell, $fn = 6);
}

module tray()
    difference() {
        linear_extrude(height) rounded([width, depth], corner);
        translate([wall, wall, wall])
            linear_extrude(height) rounded([width - 2 * wall, depth - 2 * wall], corner - wall / 2);
        if (honeycomb)
            translate([corner, wall + 1, wall])
                rotate([90, 0, 0])
                    linear_extrude(wall + 2) cells([width - 2 * corner, height - wall]);
    }

module cup()
    difference() {
        cylinder(h = cup_height, d = cup_diameter);
        translate([0, 0, wall]) cylinder(h = cup_height, d = cup_diameter - 2 * wall);
    }

color(tray_color) tray();
for (side = [0, 1])
    color(cup_color)
        translate([width + cup_diameter / 2 - wall, cup_diameter / 2 + side * (depth - cup_diameter), 0])
            cup();
