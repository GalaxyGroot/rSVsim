// A loadable 8-bit counter with a "done" flag. Test input for rsvsim-debug.
module acc (
    input  logic       clk,
    input  logic       rst,
    input  logic       en,
    input  logic       load,
    input  logic [7:0] d,
    output logic [7:0] q,
    output logic       done
);
  always_ff @(posedge clk) begin
    if (rst) q <= 8'd0;
    else if (load) q <= d;
    else if (en) q <= q + 8'd1;
  end
  assign done = q >= 8'd10;
endmodule
