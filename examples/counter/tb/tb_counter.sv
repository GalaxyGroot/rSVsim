// rSVsim example testbench: plain SystemVerilog with #delays, no C++ needed.
`timescale 1ns/1ps
module tb_counter;
  bit         clk;
  bit         rst = 1;
  logic [7:0] q;

  counter #(.W(8)) dut (.clk, .reset(rst), .value(q));

  always #5 clk = ~clk;

  initial begin
    $dumpfile("counter.vcd");   // written with `rsvsim run --trace vcd`
    $dumpvars;
    #12 rst = 0;
    #100;
    $display("q=%0d at t=%0t", q, $time);
    if (q != 10) $fatal(1, "expected 10, got %0d", q);
    $display("PASS");
    $finish;
  end
endmodule
