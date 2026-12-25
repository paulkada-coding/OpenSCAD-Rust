difference() {
  cube([40, 40, 10]);
  translate([20, 20, -1]) cylinder(h = 12, r = 10, $fn = 48);
  chamfer_rim([20, 20, 10], [30, 20, 10], [0, 0, 1], 2, hole = true, $fn = 48);
}

// Shape to cut from the round edge through p to bevel it (or to add, inside a corner). up: direction its flat face looks toward, width: on each face, hole: its other face looks toward the center.
module chamfer_rim(center, p, up, width, hole = false, angle = 360) {
    size = norm(p - center);
    x = (p - center) / size;
    z = up / norm(up);
    y = cross(z, x);
    side = hole ? -1 : 1;
    first = [max(0, size - side * (width + 0.001)), 0.001];
    last = [size + side * 0.001, -width - 0.001];
    multmatrix([[x.x, y.x, z.x, center.x], [x.y, y.y, z.y, center.y], [x.z, y.z, z.z, center.z], [0, 0, 0, 1]])
        rotate_extrude(angle = angle)
            polygon([first, last, [size + side * 0.001, 0.001]]);
}
