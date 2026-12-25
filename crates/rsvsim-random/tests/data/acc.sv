// A loadable 8-bit counter with a planted bug: it wraps to 0 after 99
// instead of 255. Test input for rsvsim-random.
module acc (
    input  logic       clk,
    input  logic       rst,
    input  logic       en,
    input  logic       load,
    input  logic [7:0] d,
    output logic [7:0] q
);
  always_ff @(posedge clk) begin
    if (rst) q <= 8'd0;
    else if (load) q <= d;
    else if (en) q <= (q == 8'd99) ? 8'd0 : q + 8'd1;  // planted bug
  end
endmodule
