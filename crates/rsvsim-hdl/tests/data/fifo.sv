// Test input written for rSVsim (not from Marlin's examples).
`define DATA_W 8
module fifo #(
    parameter int DEPTH = 16,
    parameter int W = `DATA_W,
    localparam int AW = $clog2(DEPTH)
) (
    input  logic          clk,
    input  logic          rst_n,
    input  logic [W-1:0]  wdata,   // write data
    input  logic          we,
    output logic [W-1:0]  rdata,
    output logic [AW:0]   count,
    output logic          full, empty
);
endmodule

module counter (clk, reset, value);
  input clk;
  input reset;
  output reg [7:0] value;
endmodule
