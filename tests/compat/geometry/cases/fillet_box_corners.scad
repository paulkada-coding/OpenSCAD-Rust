translate([5, 5, 5]) difference() {
    cube(20);
    fillet_edge([0, 0, 0], [20, 0, 0], [0, -1, 0], [0, 0, -1], 3, $fn = 64);
    fillet_edge([0, 0, 0], [0, 20, 0], [0, 0, -1], [-1, 0, 0], 3, $fn = 64);
    fillet_edge([0, 0, 0], [0, 0, 20], [-1, 0, 0], [0, -1, 0], 3, $fn = 64);
    fillet_edge([20, 0, 0], [20, 20, 0], [1, 0, 0], [0, 0, -1], 3, $fn = 64);
    fillet_edge([20, 0, 0], [20, 0, 20], [0, -1, 0], [1, 0, 0], 3, $fn = 64);
    fillet_edge([0, 20, 0], [20, 20, 0], [0, 0, -1], [0, 1, 0], 3, $fn = 64);
    fillet_edge([0, 20, 0], [0, 20, 20], [0, 1, 0], [-1, 0, 0], 3, $fn = 64);
    fillet_edge([20, 20, 0], [20, 20, 20], [1, 0, 0], [0, 1, 0], 3, $fn = 64);
    fillet_edge([0, 0, 20], [20, 0, 20], [0, 0, 1], [0, -1, 0], 3, $fn = 64);
    fillet_edge([0, 0, 20], [0, 20, 20], [-1, 0, 0], [0, 0, 1], 3, $fn = 64);
    fillet_edge([20, 0, 20], [20, 20, 20], [0, 0, 1], [1, 0, 0], 3, $fn = 64);
    fillet_edge([0, 20, 20], [20, 20, 20], [0, 1, 0], [0, 0, 1], 3, $fn = 64);
    fillet_corner([0, 0, 0], [0, -1, 0], [0, 0, -1], [-1, 0, 0], 3, $fn = 64);
    fillet_corner([20, 0, 0], [0, -1, 0], [0, 0, -1], [1, 0, 0], 3, $fn = 64);
    fillet_corner([0, 20, 0], [0, 0, -1], [-1, 0, 0], [0, 1, 0], 3, $fn = 64);
    fillet_corner([0, 0, 20], [-1, 0, 0], [0, -1, 0], [0, 0, 1], 3, $fn = 64);
    fillet_corner([20, 20, 0], [1, 0, 0], [0, 0, -1], [0, 1, 0], 3, $fn = 64);
    fillet_corner([20, 0, 20], [0, -1, 0], [1, 0, 0], [0, 0, 1], 3, $fn = 64);
    fillet_corner([0, 20, 20], [0, 1, 0], [-1, 0, 0], [0, 0, 1], 3, $fn = 64);
    fillet_corner([20, 20, 20], [1, 0, 0], [0, 1, 0], [0, 0, 1], 3, $fn = 64);
}

// Shape to cut from the edge p1-p2 to round it (or to add, inside a corner). a, b: directions its two faces look toward, r: radius, over: extra length at the ends.
module fillet_edge(p1, p2, a, b, r, over = [0.001, 0.001]) {
    z = (p2 - p1) / norm(p2 - p1);
    x = a / norm(a);
    y = cross(z, x);
    turn = atan2(b * y, b * x);
    steps = max(1, ceil(abs(turn) / 360 * ($fn > 0 ? $fn : max(5, min(360 / $fa, 2 * PI * r / $fs)))));
    far = r * tan(turn / 2);
    reach = far + 0.001 / tan(turn / steps / 2);
    arc = [for (i = [1:1:steps - 1]) [r * cos(i * turn / steps) - r, r * sin(i * turn / steps) - far]];
    first = [0.001, -reach];
    last = 0.001 * [cos(turn), sin(turn)] + reach * [-sin(turn), cos(turn)];
    multmatrix([[x.x, y.x, z.x, p1.x], [x.y, y.y, z.y, p1.y], [x.z, y.z, z.z, p1.z], [0, 0, 0, 1]])
        translate([0, 0, -over[0]])
            linear_extrude(height = norm(p2 - p1) + over[0] + over[1])
                polygon(concat([first], arc, [last, [0.001, 0.001 * tan(turn / 2)]]));
}

// Shape that makes round the corner p where three fillet_edge meet. a, b, c: directions its three faces look toward, r: radius.
module fillet_corner(p, a, b, c, r) {
    x = a / norm(a);
    y = b / norm(b);
    z = c / norm(c);
    o = p - r * (x + y + z);
    steps = max(1, ceil(($fn > 0 ? $fn : max(5, min(360 / $fa, 2 * PI * r / $fs))) / 4));
    multmatrix([[x.x, y.x, z.x, o.x], [x.y, y.y, z.y, o.y], [x.z, y.z, z.z, o.z], [0, 0, 0, 1]])
        difference() {
            cube(r + 0.001);
            rotate_extrude(angle = 90, $fn = 4 * steps)
                polygon(concat([[0, 0]], [for (i = [0:1:steps]) r * [cos(i * 90 / steps), sin(i * 90 / steps)]]));
        }
}
