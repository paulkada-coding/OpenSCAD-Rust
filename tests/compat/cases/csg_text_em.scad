text("A", em = 10);
text("B", size = 10, em = 20);
text("C", size = 10, em = undef);
text("D", em = "bad");
echo(textmetrics("E", em = 10));
echo(textmetrics("F", size = 10, em = 20));
echo(fontmetrics(em = 10));
echo(fontmetrics(size = 10, em = 20));
