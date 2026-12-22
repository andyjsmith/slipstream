import glob,sys
for f in glob.glob('/home/u/*perf*.csv')+glob.glob('/home/u/kwin*'):
    L=open(f).read().splitlines(); print("PERF",f,len(L)-1,"frames;",L[0]); 
    R=[l.split(',') for l in L[1:]]
    for a in R[len(R)//2:len(R)//2+7]: print("PERF  ",a)
