* CMOS inverter, written for HSPICE
*
* HSPICE only: formulas in "double quotes", a library whose section calls
* another section, .option post
.option post=2
.lib "models.lib" tt
.param supply=1.8 wn=1u ratio=2.5

vdd vdd 0 supply
vin in  0 pulse(0 supply 0.2n 20p 20p 2n 4n)

mn out in 0   0   nch w=wn         l=0.18u
mp out in vdd vdd pch w="wn*ratio" l=0.18u
cl out 0 "10f*(1+1)"

.tran 5p 8n
.measure tran tphl trig v(in) val="supply/2" rise=1 targ v(out) val="supply/2" fall=1
.measure tran tplh trig v(in) val="supply/2" fall=1 targ v(out) val="supply/2" rise=1
.measure tran delay param='(tphl+tplh)/2'
.end
