// rSVsim test input: a small design for --make json and port tests.
module counter #(parameter int W = 8) (
  input  logic         clk,
  input  logic         reset,
  output logic [W-1:0] value
);
  always_ff @(posedge clk)
    if (reset) value <= '0;
    else       value <= value + 1'b1;
endmodule
