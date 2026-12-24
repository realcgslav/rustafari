"""zapisz.py ADRES KATALOG: strona z wklejonymi stylami, bez jej skryptów, i 40 zmian z pytaniem o wymiary. Do powtarzalnych pomiarów."""
import re,sys,urllib.request,urllib.parse,os
u,d=sys.argv[1:]; ua={'User-Agent':'Rustafari/0.1','Accept-Encoding':'identity'}
get=lambda x: urllib.request.urlopen(urllib.request.Request(x,headers=ua),timeout=30).read().decode('utf-8','replace')
h=get(u); h=re.sub(r'<script\b.*?</script>','',h,flags=re.S|re.I)
def css(m):
    t=m.group(0); r=re.search(r'href="([^"]+)"',t)
    if 'stylesheet' not in t or not r: return '' if 'preload' in t else t
    try: return '<style>'+get(urllib.parse.urljoin(u,r.group(1).replace('&amp;','&')))+'</style>'
    except Exception as e: print(e); return ''
h=re.sub(r'<link\b[^>]*>',css,h,flags=re.I)
S='''<script>addEventListener('load',()=>{const hs=[...document.querySelectorAll('h2,h3')];let s=0;
for(let i=0;i<40;i++){hs[i%hs.length].textContent+=' dopisany dłuższy tekst nagłówka '+i;s+=document.body.offsetHeight}
document.title='suma '+s})</script>'''
h=h.replace('</body>',S+'</body>') if '</body>' in h else h+S
open(os.path.join(d,'strona.html'),'w').write(h); print(len(h))
