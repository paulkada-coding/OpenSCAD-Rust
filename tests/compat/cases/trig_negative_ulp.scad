// Double-double octant-reduced degree trig avoids libm 1-ULP drift on negative angles.
echo(sin(-1e-16), cos(-1e-16));
echo(sin(-23.29218), cos(-23.29218));
echo(sin(-90 * 0.258802), cos(-90 * 0.258802));
echo((sin(-90 * (0.258802 + pow(2, -52))) - sin(-90 * 0.258802)) * 1e15);
