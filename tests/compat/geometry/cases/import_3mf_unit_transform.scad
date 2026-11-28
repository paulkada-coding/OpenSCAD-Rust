// 3MF import: the build transform applies, the unit (inch) is ignored
difference() {
  import("data/inch_transform.3mf");
  translate([100, 0, 0]) cube(4, center = true);
}
