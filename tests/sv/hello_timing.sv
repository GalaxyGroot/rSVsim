// rSVsim test input: a plain SystemVerilog testbench with #delays.
`timescale 1ns/1ps
module hello_timing;
  bit clk;    // 2-state: starts at 0, no initializer (lint PROCASSINIT)
  int ticks;
  always #5 clk = ~clk;
  always @(posedge clk) ticks <= ticks + 1;
  initial begin
    $display("Hello from Verilator at t=%0t", $time);
    #100;
    $display("ticks=%0d at t=%0t", ticks, $time);
    if (ticks != 10) $fatal(1, "expected 10 ticks, got %0d", ticks);
    $display("PASS");
    $finish;
  end
endmodule
