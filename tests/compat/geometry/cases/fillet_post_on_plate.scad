cube([40, 40, 5]);
union() {
    translate([20, 20, 0]) cylinder(h = 20, r = 10, $fn = 48);
    fillet_rim([20, 20, 5], [30, 20, 5], [0, 0, -1], 2, hole = true, $fn = 48);
}

// Shape to cut from the round edge through p to round it (or to add, inside a corner). up: direction its flat face looks toward, r: radius, hole: its other face looks toward the center.
module fillet_rim(center, p, up, r, hole = false, angle = 360) {
    size = norm(p - center);
    x = (p - center) / size;
    z = up / norm(up);
    y = cross(z, x);
    side = hole ? -1 : 1;
    steps = max(1, ceil(($fn > 0 ? $fn : max(5, min(360 / $fa, 2 * PI * r / $fs))) / 4));
    reach = r + 0.001 / tan(45 / steps);
    arc = [for (i = [1:1:steps - 1]) [size - side * r * (1 - sin(i * 90 / steps)), -r * (1 - cos(i * 90 / steps))]];
    first = [max(0, size - side * reach), 0.001];
    last = [size + side * 0.001, -reach];
    multmatrix([[x.x, y.x, z.x, center.x], [x.y, y.y, z.y, center.y], [x.z, y.z, z.z, center.z], [0, 0, 0, 1]])
        rotate_extrude(angle = angle)
            polygon(concat([first], arc, [last, [size + side * 0.001, 0.001]]));
}
