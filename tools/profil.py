"""Profil programu bez `perf` i uprawnień: profil.py PROGRAM ARG…

Próbka stosu co 10 ms czasu procesora. Program ładuje próbnik sam dla siebie przez LD_PRELOAD.
KTO=fragment nazwy pokazuje, skąd jest wołana dana funkcja, a W=fragment ogranicza profil do jej wnętrza."""
import bisect,collections,os,re,struct,subprocess,sys
T=os.path.dirname(os.path.abspath(__file__)); D=os.path.join(T,'..','target','tmp',''); F=D+'probki.bin'; prog=os.path.abspath(sys.argv[1])
os.makedirs(D,exist_ok=True)
subprocess.run(['gcc','-O2','-shared','-fPIC','-o',D+'probnik.so',os.path.join(T,'probnik.c')],check=True)
subprocess.run([prog]+sys.argv[2:],env=dict(os.environ,LD_PRELOAD=D+'probnik.so',PROBNIK=F),stdout=subprocess.DEVNULL)
base=min(int(l.split('-')[0],16) for l in open(F+'.map') if l.rstrip().endswith(prog))
sy=sorted((int(a,16),n) for a,t,n in (l.split(' ',2) for l in subprocess.run(['nm','-C','--defined-only',prog],capture_output=True,text=True).stdout.splitlines() if l[0] in '0123456789abcdef') if t in 'tT')
A=[s[0] for s in sy]; end=max(A)+100000
def name(a):
    a-=base
    if not 0<=a<end: return '[lib]'
    return re.sub(r'::h[0-9a-f]{16}$|<impl [^>]*>','',sy[bisect.bisect(A,a)-1][1].strip())
d=open(F,'rb').read(); i=0; S=[]
while i+8<=len(d):
    n,=struct.unpack('q',d[i:i+8]); i+=8; S.append([name(a) for a in struct.unpack(f'{n}q',d[i:i+8*n])][2:]); i+=8*n
if os.environ.get('W'):
    S=[x[:i+1] for x in S for i in [next((i for i,f in enumerate(x) if os.environ['W'] in f),None)] if i is not None]
top=collections.Counter(next((x for x in s if x!='[lib]'),'?') for s in S); inc=collections.Counter(x for s in S for x in set(s))
N=len(S); print('próbek',N); print('--- samo'); [print(f'{100*v/N:5.1f}% {k[-150:]}') for k,v in top.most_common(18)]; print('--- razem z wołanymi'); [print(f'{100*v/N:5.1f}% {k[:130]}') for k,v in inc.most_common(45)]

if os.environ.get('KTO'):
    w=os.environ['KTO']; c=collections.Counter()
    for x in S:
        i=next((i for i,f in enumerate(x) if w in f),None)
        if i is not None: c[' < '.join(re.sub(r'^.*::(?=\w+$|\{)','',f)[-60:] for f in x[i+1:i+6])]+=1
    print('--- kto woła',w); [print(f'{100*v/N:5.1f}% {k}') for k,v in c.most_common(12)]
