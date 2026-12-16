//! Static dashboard pages — the CLI's `dashboard file.sql out.html` and
//! `serve --dashboards`. Both share one page shell: the theme's CSS tokens +
//! `web/theme-base.css` (the browser's dashboard stylesheet), the dashboard
//! header (title / brand / logo), the panels and a small hover script.

use crate::format::escape_xml as esc;
use crate::theme::{self, ResolvedTheme};

/// Hover tooltips + click-to-focus a series, wired from the `<title>` each SVG
/// mark carries. Static (no wasm).
pub const HOVER_SCRIPT: &str = r#"(function(){
  var tip=document.getElementById('dp-tip'), selected=null;
  var marks=[].slice.call(document.querySelectorAll('.panel svg rect,.panel svg circle,.panel svg polygon,.panel svg polyline'))
    .filter(function(el){var t=el.querySelector('title');return t&&t.textContent.trim();});
  function apply(){marks.forEach(function(el){var s=el.getAttribute('data-series');el.style.opacity=(!selected||s===selected)?'':'0.15';});}
  marks.forEach(function(el){
    var t=el.querySelector('title'), txt=t.textContent;
    var series=txt.indexOf(': ')>=0?txt.slice(0,txt.lastIndexOf(': ')):txt;
    el.removeChild(t); el.setAttribute('data-series',series); el.classList.add('dp-hit'); el.style.cursor='pointer';
    el.addEventListener('mouseenter',function(){tip.textContent=txt;tip.classList.add('show');});
    el.addEventListener('mousemove',function(e){tip.style.left=(e.clientX+14)+'px';tip.style.top=(e.clientY+14)+'px';});
    el.addEventListener('mouseleave',function(){tip.classList.remove('show');});
    el.addEventListener('click',function(e){e.stopPropagation();selected=(selected===series)?null:series;apply();});
  });
  document.addEventListener('click',function(){if(selected!==null){selected=null;apply();}});
})();"#;

/// Keeps a `::ASOF` chip current: re-reads `data-asof` against the viewer's
/// clock and writes the time in the viewer's zone and the page language
/// (same wording as `web/app.js`'s chip, in the page language: #877); amber past `data-stale` seconds. A
/// date-only chip (`data-asof-day`) reads as a calendar day instead — no
/// time, no time-zone shift (#282).
pub const ASOF_SCRIPT: &str = r#"(function(){
  var c=document.querySelector('.dp-asof[data-asof]'); if(!c) return;
  var at=+c.getAttribute('data-asof'), st=+c.getAttribute('data-stale')||0, lang=document.documentElement.lang||undefined;
  var day=c.getAttribute('data-asof-day');
  var lg=String(lang||'en').slice(0,2).toLowerCase(),W=lg==='de'?['Stand:','gerade eben','heute','vor # Min.','vor # Std.','vor # Tagen']:lg==='fr'?['Données au','à l’instant','aujourd’hui','il y a # min','il y a # h','il y a # j']:['Data as of','just now','today','# min ago','# h ago','# d ago'];
  function w(i,n){return W[i].replace('#',n);}
  function rel(s){s=Math.max(0,s);return s<60?W[1]:s<3600?w(3,Math.floor(s/60)):s<172800?w(4,Math.floor(s/3600)):w(5,Math.floor(s/86400));}
  function tick(){
    if(day){var p=day.split('-'),d=new Date(+p[0],+p[1]-1,+p[2]),now=Date.now(),n=new Date(now),days=Math.round((new Date(n.getFullYear(),n.getMonth(),n.getDate())-d)/864e5),t,age=(now-d.getTime())/1000;
      try{t=d.toLocaleDateString(lang);}catch(e){t=day;}
      c.textContent=W[0]+' '+t+' ('+(days<=0?W[2]:w(5,days))+')'; c.title=day; c.classList.toggle('stale',st>0&&age>st); return;}
    var d=new Date(at),now=Date.now(),age=(now-at)/1000,t;
    try{t=d.toLocaleTimeString(lang,{hour:'2-digit',minute:'2-digit'});if(d.toDateString()!==new Date(now).toDateString())t=d.toLocaleDateString(lang)+' '+t;}catch(e){t=d.toISOString().slice(0,16).replace('T',' ');}
    c.textContent=W[0]+' '+t+' ('+rel(age)+')'; c.title=d.toString(); c.classList.toggle('stale',st>0&&age>st);}
  tick(); setInterval(tick,60000);
})();"#;

/// A no-JS `form.controls` (the `@param` selects of `serve --dashboards`'
/// script-free pages) submits on change, same as a JS-driven dashboard's own
/// control would; the HTML keeps a visible submit button so the page still
/// works with this script blocked or absent (#557: the CSP (#252) forbids
/// the inline `onchange` attribute this replaced — a bare event-handler
/// attribute isn't covered by a script nonce).
pub const CONTROLS_SCRIPT: &str = r#"(function(){
  [].slice.call(document.querySelectorAll('form.controls select')).forEach(function(el){
    el.addEventListener('change',function(){el.form.submit();});
  });
})();"#;

/// What goes on a static page.
pub struct StaticPage<'a> {
    pub theme: &'a ResolvedTheme,
    /// `<title>` when the dashboard sets no `::DASHBOARD_TITLE`.
    pub fallback_title: &'a str,
    /// The dashboard's `-- @description`, under the title (#1345); text.
    pub description: Option<&'a str>,
    /// A line under the header (e.g. "rendered from x.sql · 4 panels"); HTML.
    pub subtitle_html: String,
    /// Extra `<head>` markup (e.g. a meta refresh).
    pub head_extra: String,
    /// Controls (served parameter form), HTML.
    pub controls_html: String,
    /// The panels (`<figure class="panel">…` / `<h2 class="section">…`), HTML.
    pub panels_html: String,
    /// Fit the panels to the window ([`static_fit`]: a top-level `::FIT`
    /// in a dashboard without tabs).
    pub fit: bool,
    /// A `-- @layout story` (#1468): one reading column, its parts one
    /// after another with a contents list, and its title block.
    pub story: Option<StoryHead>,
}

/// A story's title block on a static page (#1468): `-- @author` and
/// `-- @date` as a byline, `-- @abstract` under it; all text.
#[derive(Default)]
pub struct StoryHead {
    pub author: Option<String>,
    pub date: Option<String>,
    pub r#abstract: Option<String>,
    /// `-- @format slides` (#1468 R6): the page is a slide deck — a title
    /// slide, then a slide per part and section ([`SLIDES_SCRIPT`]).
    pub slides: bool,
}

impl StoryHead {
    /// From the dashboard's header; `today` as a date is the day drawn
    /// (in the browser, where the clock is the page's, it stays `today`
    /// for the caller to fill in).
    pub fn of(m: &crate::host::serving::DashboardMeta) -> Self {
        let date = m.date.as_ref().map(|d| {
            if d.eq_ignore_ascii_case("today") && cfg!(not(target_arch = "wasm32")) {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                crate::host::serving::iso_date_of_unix(now)
            } else {
                d.clone()
            }
        });
        StoryHead {
            author: m.author.clone(),
            date,
            r#abstract: m.r#abstract.clone(),
            slides: m.format.as_deref() == Some("slides"),
        }
    }

    fn html(&self) -> String {
        let by: Vec<&str> = [&self.author, &self.date]
            .into_iter()
            .flatten()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        let mut out = String::new();
        if !by.is_empty() {
            out.push_str(&format!(
                "<p class=\"story-byline\">{}</p>",
                esc(&by.join(" · "))
            ));
        }
        if let Some(a) = self
            .r#abstract
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            let ps: String = a
                .split("\n\n")
                .map(|p| format!("<p>{}</p>", esc(p.trim())))
                .collect();
            out.push_str(&format!(
                "<div class=\"story-abstract\" role=\"doc-abstract\">{ps}</div>"
            ));
        }
        out
    }
}

/// A story's reading column on a static page (#1468), in px: its drawings'
/// width (the column less a card's padding and border).
pub const STORY_PX: u32 = 700;

/// The static story's column: parts one after another under their headings
/// (no tab bar), a numbered contents list, panels the column's width.
const STORY_CSS: &str = ".dp-story-static>.grid{display:block;max-width:742px;margin:0 auto}\
.dp-columns{display:flex;gap:28px;align-items:flex-start}.dp-column{flex:1 1 0;min-width:0}.dp-column img{max-width:100%;height:auto}\
@media (max-width:640px){.grid .dp-columns{flex-direction:column;gap:12px}}\
.dp-story-static>.grid>*,.dp-story-static section.dp-tab>*{margin:0 0 1.15rem}\
.dp-story-static section.dp-tab{display:block;scroll-margin-top:1rem}\
.dp-story-static h2.dp-tab-title{margin-top:2.4rem}\
.dp-story-static .panel svg{max-width:100%;height:auto}\
.dp-toc{margin:1.2rem 0 1.6rem;padding:.8rem 1rem;border:1px solid var(--ax-line);border-radius:10px}\
.dp-toc b{display:block;margin-bottom:.3rem;font-size:.8rem;letter-spacing:.06em;text-transform:uppercase;color:var(--ax-muted)}\
.dp-toc ol{margin:0;padding-left:1.4rem}.dp-toc li{margin:.2rem 0}\
.dp-toc a{color:var(--ax-link);text-decoration:none}.dp-toc a:hover{text-decoration:underline}\
.dp-story-static .md-plain{padding-inline:0}.dp-story-static figure[id]{scroll-margin-top:1rem}\
.dp-story-static .story-byline{margin:.6rem 0 0;font-weight:600}\
.dp-story-static .story-abstract{margin:1rem 0 0;padding:.1rem 0 .1rem 1rem;border-left:3px solid var(--ax-line);line-height:1.6}";

/// Slides (#1468 R6): the deck's look — a 1280 × 720 stage per slide,
/// scaled to the window by [`SLIDES_SCRIPT`]; printed one slide a page.
/// Only under `.dp-deck`, which the script makes: without it the page stays
/// the story's reading column.
const SLIDES_CSS: &str = "body.dp-slides-on{margin:0;padding:0;overflow:hidden;background:#111}body.dp-slides-on>.grid{display:none}\
.dp-deck{position:fixed;inset:0;display:grid;place-items:center}\
.dp-slide{display:none;width:1280px;height:720px;box-sizing:border-box;padding:56px 72px 52px;background:var(--ax-bg);color:var(--ax-ink);overflow:hidden;transform-origin:center center;position:absolute}\
.dp-slide.on{display:block}\
.dp-slide-in{transform-origin:top left;font-size:24px;line-height:1.45}\
.dp-slide-in>*{margin:0 0 18px}\
.dp-slide h1,.dp-slide .dp-title{font-size:52px;line-height:1.15;margin:0 0 14px}\
.dp-slide h2.dp-tab-title{font-size:40px;margin:0 0 22px}\
.dp-slide h3.dp-subtab{font-size:32px;margin:0 0 20px}\
.dp-slide .panel svg{max-width:100%;max-height:470px;width:auto;height:auto}\
.dp-shapes{display:none}.dp-slide .dp-shapes{display:block}\
.dp-shape{box-sizing:border-box;display:flex;align-items:center;justify-content:center;text-align:center;padding:10px 14px;font-size:21px;line-height:1.3;overflow:hidden;color:var(--ax-ink)}\
.dp-shape>div{max-width:100%}.dp-shape p{margin:0 0 .3em}.dp-shape p:last-child{margin:0}\
.dp-shape-at{position:absolute;z-index:1}.dp-shape-round,.dp-shape-card{border-radius:10px}.dp-shape-ellipse{border-radius:50%}\
.dp-shape-diamond{clip-path:polygon(50% 0,100% 50%,50% 100%,0 50%);background:var(--dp-line)!important}\
.dp-shape-diamond:not(.dp-shape-at){position:relative}\
.dp-shape-diamond::before{content:\"\";position:absolute;inset:3px;clip-path:polygon(50% 0,100% 50%,50% 100%,0 50%);background:var(--dp-fill)}.dp-shape-diamond>div{position:relative}\
.dp-shape-card{align-items:flex-start;justify-content:flex-start;text-align:left;box-shadow:0 1px 4px rgba(0,0,0,.12)}\
.dp-shape-top{display:flex;gap:10px;align-items:center;margin:0 0 .4em}.dp-shape:not(.dp-shape-card) .dp-shape-top{justify-content:center}\
.dp-shape .dp-shape-top svg.dp-shape-icon{width:1.9em;height:1.9em;max-height:none;flex:none}.dp-shape-top .dp-shape-n{margin:0}\
.dp-shape-n{display:inline-grid;place-items:center;min-width:1.6em;height:1.6em;border-radius:50%;background:var(--ax-accent);color:#fff;font-size:.85em;margin:0 0 .4em}\
.dp-shape-t{display:block;font-size:1.1em;margin:0 0 .35em;padding-bottom:.3em;border-bottom:2px solid var(--ax-accent)}\
.dp-shape-pic{display:block;max-width:100%;margin-top:.5em}\
.dp-shape-row{display:flex;gap:28px;align-items:stretch}.dp-shape-row>.dp-shape{flex:1 1 0}\
.dp-arrows{position:absolute;inset:0;width:1280px;height:720px;pointer-events:none;z-index:2;overflow:visible}.dp-arrow{display:none}\
.dp-slide.dp-slide-title .dp-slide-in{position:absolute;top:50%;left:72px;right:72px;transform:translateY(-50%)}\
.dp-deck-bar{position:fixed;left:0;right:0;bottom:0;height:4px;background:rgba(255,255,255,.15)}\
.dp-deck-bar i{display:block;height:100%;background:var(--ax-accent);transition:width .2s}\
.dp-deck-n{position:fixed;right:14px;bottom:10px;font:13px/1 system-ui,sans-serif;color:#bbb;font-variant-numeric:tabular-nums}\
@media (prefers-reduced-motion:reduce){.dp-deck-bar i{transition:none}}\
@media print{@page{size:1280px 720px;margin:0}html,body.dp-slides-on{margin:0;padding:0;overflow:visible;background:none}\
.dp-deck{position:static;display:block}.dp-slide{display:block;position:relative;transform:none!important;break-after:page;break-inside:avoid}\
.dp-slide:last-child{break-after:auto}body.dp-slides-on .dp-tip,.dp-deck-bar,.dp-deck-n{display:none}}";

/// Slides (#1468 R6): the story's column split into slides — the title
/// block first, then one at each part (`section.dp-tab`) and section
/// (`h3.dp-subtab`). → / Space / PageDown next, ← / PageUp back, Home / End,
/// F full screen; a click on the right two thirds goes on, on the left
/// third back; `#/3` is the third slide. A slide too tall for its stage is
/// shrunk to fit.
const SLIDES_SCRIPT: &str = "(function(){var g=document.querySelector('.grid');if(!g)return;\
var deck=document.createElement('div');deck.className='dp-deck';var slides=[],cur=null;\
function slide(t){var s=document.createElement('section');s.className='dp-slide'+(t?' dp-slide-title':'');\
var i=document.createElement('div');i.className='dp-slide-in';s.appendChild(i);deck.appendChild(s);slides.push(s);cur=i;return i}\
slide(true);[].slice.call(g.children).forEach(function(c){\
if(c.matches('section.dp-tab')){var kids=[].slice.call(c.children);slide(false);\
kids.forEach(function(k){if(k.matches('h3.dp-subtab')&&cur.children.length>(cur.firstChild&&cur.firstChild.matches('h2')?1:0))slide(false);cur.appendChild(k)});}\
else if(!c.matches('.dp-toc,.dp-src'))cur.appendChild(c)});\
if(slides.length<2)return;\
slides.forEach(function(s){[].slice.call(s.querySelectorAll('.dp-shape-at')).forEach(function(b){s.appendChild(b)})});\
function arrows(s){var o=s.querySelector('svg.dp-arrows');if(o)o.remove();var as=s.querySelectorAll('.dp-arrow');if(!as.length)return;\
var NS='http://www.w3.org/2000/svg',sv=document.createElementNS(NS,'svg');sv.setAttribute('class','dp-arrows');sv.setAttribute('viewBox','0 0 1280 720');\
var sr=s.getBoundingClientRect(),k=sr.width/1280||1;function box(id){var b=null;[].forEach.call(s.querySelectorAll('.dp-shape'),function(e){if(e.getAttribute('data-id')===id)b=e});\
if(!b)return null;var r=b.getBoundingClientRect();return{x:(r.left-sr.left)/k,y:(r.top-sr.top)/k,w:r.width/k,h:r.height/k,e:b.classList.contains('dp-shape-ellipse')?1:b.classList.contains('dp-shape-diamond')?2:0}}\
function cut(c,w,h,dx,dy,e){if(e){var t=e===1?1/Math.hypot(dx/(w/2),dy/(h/2)):1/(Math.abs(dx)/(w/2)+Math.abs(dy)/(h/2));return[c[0]+dx*t,c[1]+dy*t]}var tx=Math.abs(dx)>1e-9?w/2/Math.abs(dx):1/0,ty=Math.abs(dy)>1e-9?h/2/Math.abs(dy):1/0,t=Math.min(tx,ty);return[c[0]+dx*t,c[1]+dy*t]}\
function el(n,a){var e=document.createElementNS(NS,n);for(var q in a)e.setAttribute(q,a[q]);sv.appendChild(e);return e}\
[].forEach.call(as,function(a){var p=box(a.getAttribute('data-from')),q=box(a.getAttribute('data-to'));if(!p||!q)return;\
var cp=[p.x+p.w/2,p.y+p.h/2],cq=[q.x+q.w/2,q.y+q.h/2],dx=cq[0]-cp[0],dy=cq[1]-cp[1],u=cut(cp,p.w,p.h,dx,dy,p.e),v=cut(cq,q.w,q.h,-dx,-dy,q.e);\
var c=a.getAttribute('data-color'),L=Math.hypot(v[0]-u[0],v[1]-u[1])||1,ux=(v[0]-u[0])/L,uy=(v[1]-u[1])/L,hx=v[0]-ux*14,hy=v[1]-uy*14;\
var ln=el('line',{x1:u[0],y1:u[1],x2:hx,y2:hy,'stroke-width':3,'stroke-linecap':'round'});ln.style.stroke=c;if(a.hasAttribute('data-dashed'))ln.setAttribute('stroke-dasharray','9 7');\
var hd=el('polygon',{points:v[0]+','+v[1]+' '+(hx-uy*7)+','+(hy+ux*7)+' '+(hx+uy*7)+','+(hy-ux*7)});hd.style.fill=c;\
var t=a.getAttribute('data-label');if(t){var tx=el('text',{x:(u[0]+v[0])/2,y:(u[1]+v[1])/2-8,'text-anchor':'middle','font-size':18,'paint-order':'stroke','stroke-width':5,'stroke-linejoin':'round'});\
tx.style.fill='var(--ax-ink)';tx.style.stroke='var(--ax-bg)';tx.textContent=t}});s.appendChild(sv)}\
document.body.appendChild(deck);document.body.classList.add('dp-slides-on');document.documentElement.style.fontSize='26px';\
var bar=document.createElement('div');bar.className='dp-deck-bar';bar.innerHTML='<i></i>';\
var num=document.createElement('div');num.className='dp-deck-n';num.setAttribute('aria-live','polite');document.body.appendChild(bar);document.body.appendChild(num);\
var at=0;function fit(){var k=Math.min(innerWidth/1280,innerHeight/720);slides.forEach(function(s){s.style.transform='scale('+k+')'});\
var s=slides[at],i=s.firstChild;i.style.transform='';var room=720-108,h=i.scrollHeight;if(h>room){var f=room/h;i.style.transform='scale('+f+')';i.style.width=(100/f)+'%'}}\
function go(n){at=Math.max(0,Math.min(slides.length-1,n));slides.forEach(function(s,j){s.classList.toggle('on',j===at)});\
num.textContent=(at+1)+' / '+slides.length;bar.firstChild.style.width=(100*(at+1)/slides.length)+'%';fit();arrows(slides[at]);\
if(location.hash!=='#/'+(at+1))history.replaceState(null,'','#/'+(at+1))}\
addEventListener('keydown',function(e){if(e.altKey||e.ctrlKey||e.metaKey||/INPUT|SELECT|TEXTAREA/.test(e.target.tagName))return;\
var k=e.key;if(k==='ArrowRight'||k==='ArrowDown'||k==='PageDown'||k===' '||k==='Enter')go(at+1);\
else if(k==='ArrowLeft'||k==='ArrowUp'||k==='PageUp'||k==='Backspace')go(at-1);else if(k==='Home')go(0);else if(k==='End')go(slides.length-1);\
else if(k==='f'||k==='F'){document.fullscreenElement?document.exitFullscreen():document.documentElement.requestFullscreen&&document.documentElement.requestFullscreen()}else return;e.preventDefault()});\
deck.addEventListener('click',function(e){if(e.target.closest('a,button,input,select,summary'))return;go(e.clientX<innerWidth/3?at-1:at+1)});\
addEventListener('resize',function(){fit();arrows(slides[at])});addEventListener('hashchange',function(){var m=/^#\\/(\\d+)$/.exec(location.hash);if(m)go(+m[1]-1)});\
var m=/^#\\/(\\d+)$/.exec(location.hash);go(m?+m[1]-1:0)})();";

/// A slide deck's ```` ```{=shapes} ```` blocks (#1516), which the Markdown
/// renderer keeps as hidden raw blocks, drawn ([`crate::shapes::Shapes::html`]).
fn deck_shapes(html: &str) -> String {
    const OPEN: &str = "<pre class=\"md-raw\" data-raw=\"shapes\" hidden><code>";
    const CLOSE: &str = "</code></pre>";
    let md = |t: &str| {
        let mut img = |_: &str| None;
        crate::markdown_html::render(
            t,
            &mut crate::markdown_html::Opts {
                breaks: false,
                tex_text: true,
                image: &mut img,
            },
        )
    };
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(a) = rest.find(OPEN) {
        let Some(b) = rest[a..].find(CLOSE) else {
            break;
        };
        out.push_str(&rest[..a]);
        let json = crate::format::unescape_xml(&rest[a + OPEN.len()..a + b]);
        match serde_json::from_str(&json) {
            Ok(v) => out.push_str(&crate::shapes::Shapes::from_json(&v).html(&md)),
            Err(_) => out.push_str(&rest[a..a + b + CLOSE.len()]),
        }
        rest = &rest[a + b + CLOSE.len()..];
    }
    out.push_str(rest);
    out
}

/// A story's parts (#1468): each `section.dp-tab` gets an id (`part-N`, as
/// in the app) and a contents list links them, when there are two or more.
fn story_parts(panels: &str) -> (String, String) {
    let open = format!("<section {TAB_CLASS} data-tab=\"");
    let mut out = String::with_capacity(panels.len() + 64);
    let mut items = String::new();
    let (mut rest, mut n) = (panels, 0);
    while let Some(i) = rest.find(&open) {
        n += 1;
        let after = &rest[i + open.len()..];
        let label = &after[..after.find('"').unwrap_or(0)];
        out.push_str(&rest[..i]);
        out.push_str(&format!("<section id=\"part-{n}\" {TAB_CLASS} data-tab=\""));
        items.push_str(&format!("<li><a href=\"#part-{n}\">{label}</a></li>"));
        rest = after;
    }
    out.push_str(rest);
    let toc = if n >= 2 {
        format!(
            "<nav class=\"dp-toc\" aria-label=\"Contents\"><b>Contents</b><ol>{items}</ol></nav>"
        )
    } else {
        String::new()
    };
    (out, toc)
}

/// The static page's 12-column grid width (#1345): a 1440 px window less
/// the page's padding; `web/theme-base.css` caps `.grid.dp-spans` at it.
pub const SPAN_GRID_PX: f64 = 1376.0;
/// The grid's gap (1.15rem).
const SPAN_GAP_PX: f64 = 18.4;

/// A phone's panel width on a static page (#1345): a 390 px screen less the
/// page's and the card's padding there (`web/theme-base.css`).
pub const PHONE_PX: u32 = 316;

/// A panel's phone drawing (#1345): [`PHONE_PX`] wide, or — a table whose
/// cells would be cut there — the narrowest of a few wider widths that cuts
/// none (up to 840 px), which the page then scrolls sideways in its card,
/// as the app does with a wide table on a phone.
pub fn phone_drawing(draw: impl Fn(u32, u32) -> String, h: u32) -> String {
    let cut = |svg: &str| svg.contains("\u{2026}<title>");
    let mut svg = draw(PHONE_PX, h);
    for w in [420, 540, 680, 840] {
        if !cut(&svg) {
            break;
        }
        svg = draw(w, h);
    }
    svg
}

/// A panel's drawing with its phone-width drawing next to it (#1345): the
/// page shows `svg.dp-wide` and, on a narrow screen, `svg.dp-narrow`
/// instead. Without a phone drawing (or when either isn't an `<svg>`, e.g.
/// an error) the panel keeps its one drawing.
pub fn with_phone(wide: String, narrow: Option<String>) -> String {
    // every top-level <svg> (a title bar is one of its own), not a nested one
    let mark = |svg: &str, class: &str| {
        let mut out = String::with_capacity(svg.len() + 64);
        let (mut depth, mut rest) = (0usize, svg);
        while let Some(i) = rest
            .find("<svg")
            .into_iter()
            .chain(rest.find("</svg>"))
            .min()
        {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            if let Some(r) = rest.strip_prefix("</svg>") {
                depth = depth.saturating_sub(1);
                out.push_str("</svg>");
                rest = r;
            } else {
                if depth == 0 && rest.starts_with("<svg ") {
                    out.push_str(&format!("<svg class=\"{class}\""));
                    rest = &rest[4..];
                } else {
                    out.push_str("<svg");
                    rest = &rest[4..];
                }
                depth += 1;
            }
        }
        out.push_str(rest);
        out
    };
    match narrow {
        Some(n) if wide.starts_with("<svg ") && n.starts_with("<svg ") => {
            format!("{}{}", mark(&wide, "dp-wide"), mark(&n, "dp-narrow"))
        }
        _ => wide,
    }
}

/// A panel's place on a static page (#1292): the `::SPAN` (of 12 columns)
/// and `::HEIGHT` statements right before it, as the browser and
/// `dashboard --svg` read them. Both apply to the next panel only.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slot {
    pub span: Option<u32>,
    pub height: Option<crate::height::PanelHeight>,
}

impl Slot {
    /// Is this statement a layout one the slot reads: `::SPAN`, `::HEIGHT`
    /// or both (`SELECT 12 ::SPAN, 680 ::HEIGHT;`, #1286) and nothing else?
    pub fn is_layout(roles: &[(usize, crate::Role)]) -> bool {
        !roles.is_empty()
            && roles
                .iter()
                .all(|(_, r)| matches!(r, crate::Role::Span | crate::Role::Height))
    }

    /// Take a `::SPAN` / `::HEIGHT` statement into the slot for the next
    /// panel, each from its own column (`cell(i)`: the first row's cell of
    /// column `i`); `false` when the statement is no such one.
    pub fn read(
        &mut self,
        roles: &[(usize, crate::Role)],
        cell: impl Fn(usize) -> Option<String>,
    ) -> bool {
        if !Self::is_layout(roles) {
            return false;
        }
        for (i, r) in roles {
            match r {
                crate::Role::Span => {
                    self.span = cell(*i)
                        .and_then(|t| t.trim().parse::<f64>().ok())
                        .filter(|n| n.is_finite() && *n >= 1.0)
                        .map(|n| (n as u32).min(12));
                }
                _ => self.height = cell(*i).and_then(|t| crate::height::PanelHeight::parse(&t)),
            }
        }
        true
    }

    /// The SQL that reads a layout statement's cells by position: its
    /// columns renamed `c0`, `c1`, … so two equal values (`6::SPAN,
    /// 6::HEIGHT`) don't share a name.
    pub fn query(roles: &[(usize, crate::Role)], sql: &str) -> String {
        let n = roles.iter().map(|(i, _)| i + 1).max().unwrap_or(1);
        let cols: Vec<String> = (0..n).map(|i| format!("c{i}")).collect();
        format!(
            "SELECT * FROM (\n{}\n) AS dp_layout({}) LIMIT 1",
            sql.trim().trim_end_matches(';'),
            cols.join(", ")
        )
    }

    /// The drawing size: 460 × 300 as before for a panel without either
    /// on a page without spans. On a page with spans (`spans`) a panel is
    /// drawn at the width it gets on the static page's 12-column grid
    /// (#1345: `SPAN_GRID_PX` wide, its 18.4 px gaps, a card's 42 px of
    /// padding and border), so it shows at its own size there instead of
    /// scaled up; one without a span takes 6 columns, as the page's CSS
    /// places it. A height sets the height (a share of the window as of a
    /// 900 px high one).
    pub fn size(&self, spans: bool) -> (u32, u32) {
        let w = match (self.span, spans) {
            (None, false) => 460,
            (s, _) => {
                let s = s.unwrap_or(6).clamp(1, 12) as f64;
                let col = (SPAN_GRID_PX - 11.0 * SPAN_GAP_PX) / 12.0;
                (s * col + (s - 1.0) * SPAN_GAP_PX - 42.0).round() as u32
            }
        };
        self.size_at(w)
    }

    /// The drawing size at `w` wide (a story's column, #1468): its height
    /// as in [`Self::size`].
    pub fn size_at(&self, w: u32) -> (u32, u32) {
        let h = self.height.map_or(300, |h| {
            h.px(w as f64, 900.0)
                .clamp(crate::height::MIN_PX, crate::height::MAX_PX)
        });
        (w, h)
    }

    /// The figure's extra class: `dp-span-N` places it on the 12-column grid
    /// a page with any span switches to (see [`render`]).
    pub fn class(&self) -> String {
        self.span
            .map(|s| format!(" dp-span-{}", s.clamp(1, 12)))
            .unwrap_or_default()
    }
}

/// Does a static page fit its panels to the window (#400)? Only for a
/// dashboard-wide `::FIT`: one outside any `::VIEW` in a dashboard with no
/// `::TAB` / `::SUBTAB` — a static page flattens tabs (every tab's panels on
/// one page) and shows a `::VIEW` group's first alternative inline, so a
/// tab's, sub-tab's or view's `::FIT` has no section of its own to fit there.
pub fn static_fit(plan: &[crate::sql::Panel]) -> bool {
    let live = |p: &&crate::sql::Panel| !p.setup;
    !plan.iter().filter(live).any(|p| p.tab_kind().is_some())
        && plan
            .iter()
            .filter(live)
            .any(|p| p.view.is_none() && p.roles.iter().any(|(_, r)| *r == crate::Role::Fit))
}

/// The static page's fit-to-screen, CSS only (no script measures anything):
/// the page is the window tall, the header keeps its height and the panels'
/// grid takes the rest in equal rows of at least 120 px — more rows than fit
/// overflow it and the page scrolls, as the live app falls back. Each chart
/// (its pre-rendered SVG, under its title) fills its panel's height, scaled uniformly by its
/// viewBox (`preserveAspectRatio` meet: crisp, not distorted).
const FIT_CSS: &str = "html{height:100%}\
body.dp-static.dp-fit{height:100vh;min-height:0;box-sizing:border-box;display:flex;flex-direction:column;margin:0}\
body.dp-fit>.grid{flex:1 1 auto;min-height:0;display:flex;flex-direction:column}\
body.dp-fit>.grid>*{flex:none}\
body.dp-fit>.grid>.dp-fit-grid{flex:1 1 auto;min-height:0;display:grid;grid-template-columns:repeat(auto-fit,minmax(440px,1fr));grid-auto-rows:minmax(120px,1fr);gap:inherit}\
body.dp-fit .dp-fit-grid>.panel{min-height:0;overflow:hidden;display:flex;flex-direction:column}\
body.dp-fit .dp-fit-grid>.panel>svg{flex:none}\
body.dp-fit .dp-fit-grid>.panel>svg:last-child{flex:1 1 0;min-height:0;width:100%;height:100%}\
body.dp-fit .dp-fit-grid>h2.section{grid-column:1/-1;align-self:end}";

/// #1248: the Step / Play controls of a chart with steps (`data-story`: a
/// `::STORY` chart, a `::DIAGRAM` or a factor graph's message schedule).
/// The app builds them with `web/anim.js`'s kit; a static or served page
/// embeds the same source (one implementation, as the app's own HTML export
/// does) and starts each stepper at its overview. The kit puts its controls
/// after the chart's holder, which on these pages is wrapped in the app's
/// `.panel-svg` first. Only pages with such a chart carry it.
fn stepper_script() -> String {
    let kit =
        include_str!("../web/anim.js").replacen("export function animKit", "function animKit", 1);
    format!(
        "(function(){{{kit}\nvar K=animKit(window);\
document.querySelectorAll('.panel svg[data-story]').forEach(function(s){{\
var p=s.closest('.panel');if(!p)return;\
if(s.parentElement===p){{var h=document.createElement('div');h.className='panel-svg';s.before(h);h.append(s);}}\
K.story(p,s);}});}})();"
    )
}

/// #1240: uppercased labels keep their Greek letters as written (μ, not M).
/// The page embeds `web/nocase.js` (the app's own function) and runs it
/// once; only pages with Greek letters carry it.
fn nocase_script() -> String {
    let f = include_str!("../web/nocase.js").replacen(
        "export function keepMathCase",
        "function keepMathCase",
        1,
    );
    format!("(function(){{{f}\nkeepMathCase(document.body);}})();")
}

/// Whether `s` has a Greek letter (the Greek and Coptic, and Greek Extended
/// blocks): the letters CSS `text-transform: uppercase` turns into Latin-looking
/// capitals.
pub(crate) fn has_greek(s: &str) -> bool {
    s.chars().any(is_greek)
}

fn is_greek(c: char) -> bool {
    matches!(c, '\u{0370}'..='\u{03ff}' | '\u{1f00}'..='\u{1fff}')
}

/// `s` in capitals, its Greek letters as written (#1240): for labels the
/// renderer uppercases itself (an SVG has no `text-transform`).
pub(crate) fn upper_keep_greek(s: &str) -> String {
    s.chars()
        .flat_map(|c| -> Box<dyn Iterator<Item = char>> {
            if is_greek(c) {
                Box::new(std::iter::once(c))
            } else {
                Box::new(c.to_uppercase())
            }
        })
        .collect()
}

/// #1345: a static page keeps the dashboard's `::TAB`s. Each tab's panels
/// sit in a `<section class="dp-tab">` under the tab's name
/// ([`tab_open`]); the section is `display: contents`, so its panels stay on
/// the page's grid. [`TABS_SCRIPT`] turns the sections into a tab bar and
/// shows one at a time; without scripts, and in print, every tab shows under
/// its heading.
pub const TAB_CLASS: &str = "class=\"dp-tab\"";

/// The opening of a tab's section, closing the one before it (`open`).
pub fn tab_open(label: &str, open: bool) -> String {
    format!(
        "{}<section {TAB_CLASS} data-tab=\"{}\"><h2 class=\"section dp-tab-title\">{}</h2>",
        if open { "</section>" } else { "" },
        esc(label),
        esc(label)
    )
}

/// An input's place on a static page (#1345): the page can't change it, so a
/// note says it shows the dashboard's default choice.
pub fn input_note(label: &str, shown: &str) -> String {
    let (label, shown) = (label.trim(), shown.trim());
    let what = if label.is_empty() {
        String::new()
    } else {
        format!("<b>{}</b>: ", esc(label))
    };
    let choice = if shown.is_empty() || shown.eq_ignore_ascii_case("null") {
        "this page shows the default choice".to_string()
    } else {
        format!("this page shows <b>{}</b>, the default", esc(shown))
    };
    format!("<p class=\"dp-input-note\">{what}{choice} — change it in the live dashboard</p>")
}

/// The tab bar uses the app's own `.tabbar` / `.tab-btn` styles (embedded with
/// the theme's CSS); only the sections' behaviour and the print view are here.
const TABS_CSS: &str = "section.dp-tab{display:contents}section.dp-tab[hidden]{display:none}\
.dp-tabs-on h2.dp-tab-title{display:none}\
@media print{.tabbar{display:none}section.dp-tab[hidden]{display:contents}.dp-tabs-on h2.dp-tab-title{display:flex}}";

const TABS_SCRIPT: &str = "(function(){var s=[].slice.call(document.querySelectorAll('section.dp-tab'));\
if(s.length<2)return;var nav=document.createElement('div');\
nav.className='tabbar';nav.setAttribute('role','tablist');\
var bs=s.map(function(sec,i){var b=document.createElement('button');b.type='button';b.className='tab-btn';\
b.setAttribute('role','tab');b.textContent=sec.getAttribute('data-tab');\
b.addEventListener('click',function(){show(i);});nav.append(b);return b;});\
function show(k){s.forEach(function(sec,i){sec.hidden=i!==k;bs[i].classList.toggle('active',i===k);\
bs[i].setAttribute('aria-selected',i===k?'true':'false');});window.dispatchEvent(new Event('resize'));}\
s[0].parentElement.insertBefore(nav,s[0]);document.body.classList.add('dp-tabs-on');show(0);})();";

/// Render a static page.
pub fn render(p: &StaticPage) -> String {
    let t = p.theme;
    let title = theme::page_title(t, p.fallback_title);
    // Without an author title the page still names itself.
    let b = &t.brand;
    let header = if b.title.is_none() && b.name.is_none() && b.logo.is_none() {
        format!(
            "<div class=\"dp-head\"><div class=\"dp-head-text\"><h1 class=\"dp-title\">{}</h1></div>{}</div>",
            esc(p.fallback_title),
            theme::asof_html(t)
        )
    } else {
        theme::header_html(t)
    };
    // the dashboard's description (#1345), then the source line
    let mut sub = p
        .description
        .filter(|d| !d.trim().is_empty())
        .map(|d| format!("<p class=\"dp-desc\">{}</p>", esc(d.trim())))
        .unwrap_or_default();
    if let Some(h) = &p.story {
        sub.push_str(&h.html());
    }
    if !p.subtitle_html.is_empty() {
        sub.push_str(&format!("<div class=\"dp-src\">{}</div>", p.subtitle_html));
    }
    let tabs_on = p.story.is_none() && p.panels_html.contains(TAB_CLASS);
    let (panels_html, toc) = match p.story {
        Some(_) => story_parts(&p.panels_html),
        None => (p.panels_html.clone(), String::new()),
    };
    // slides (#1468 R6): no contents list; the deck is the way through
    let slides = p.story.as_ref().is_some_and(|h| h.slides);
    if !slides {
        sub.push_str(&toc);
    }
    // #1516: a deck draws its boxes and arrows (a page keeps them hidden)
    let panels_html = if slides {
        deck_shapes(&panels_html)
    } else {
        panels_html
    };
    format!(
        "<!doctype html><html lang=\"{lang}\" data-theme=\"{name}\" data-variant=\"{variant}\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">{head_extra}{favicon}<title>{title}</title>\
<style>{css}{fit_css}{tabs_css}{story_css}</style></head>\
<body class=\"dp-static{fit_class}{story_class}\"><div class=\"grid{spans}\">{header}{sub}{controls}{panels}</div>\
<div id=\"dp-tip\" class=\"dp-tip\"></div><script>{HOVER_SCRIPT}{ASOF_SCRIPT}{CONTROLS_SCRIPT}{stepper}{nocase}{tabs}{slides_js}</script></body></html>",
        lang = esc(t.locale.as_deref().unwrap_or("en")),
        name = esc(&t.name),
        variant = t.variant.as_str(),
        head_extra = p.head_extra,
        favicon = theme::favicon_html(t),
        title = esc(&title),
        css = theme::page_css(t),
        controls = p.controls_html,
        fit_css = if p.fit { FIT_CSS } else { "" },
        tabs_css = if tabs_on { TABS_CSS } else { "" },
        tabs = if tabs_on { TABS_SCRIPT } else { "" },
        story_css = if slides { format!("{STORY_CSS}{SLIDES_CSS}") } else if p.story.is_some() { STORY_CSS.to_string() } else { String::new() },
        slides_js = if slides { SLIDES_SCRIPT } else { "" },
        story_class = if p.story.is_some() { " dp-story-static" } else { "" },
        fit_class = if p.fit { " dp-fit" } else { "" },
        spans = if p.story.is_none() && panels_html.contains(" dp-span-") { " dp-spans" } else { "" },
        stepper = if panels_html.contains("data-story=") { stepper_script() } else { String::new() },
        nocase = if [&header, p.controls_html.as_str(), panels_html.as_str()].iter().any(|h| has_greek(h)) {
            nocase_script()
        } else {
            String::new()
        },
        panels = if p.fit {
            format!("<div class=\"dp-fit-grid\">{panels_html}</div>")
        } else {
            panels_html.clone()
        },
    )
}

/// A simple themed list page (the `serve --dashboards` index).
pub fn list(t: &ResolvedTheme, title: &str, items: &[(String, String)]) -> String {
    let lis: String = items
        .iter()
        .map(|(href, label)| format!("<li><a href=\"{}\">{}</a></li>", esc(href), esc(label)))
        .collect();
    render(&StaticPage {
        theme: t,
        fallback_title: title,
        description: None,
        subtitle_html: String::new(),
        head_extra: String::new(),
        controls_html: String::new(),
        panels_html: format!("<ul class=\"dash-list\">{lis}</ul>"),
        fit: false,
        story: None,
    })
}

/// The landing page's filters (search, tag chips, "certified only"): hides
/// the cards that don't match, then the empty groups; updates the counts.
const LANDING_SCRIPT: &str = r#"(function(){
  var q=document.getElementById('lp-q'); if(!q) return;
  var cert=document.getElementById('lp-cert'), live=document.getElementById('lp-status'),
      none=document.getElementById('lp-none'), cards=[].slice.call(document.querySelectorAll('.lp-card')),
      chips=[].slice.call(document.querySelectorAll('.lp-chip[data-tag]')), clear=document.getElementById('lp-clear');
  var fold=function(s){return s.normalize('NFKD').replace(/[̀-ͯ]/g,'').toLowerCase();};
  var pressed=function(b){return b.getAttribute('aria-pressed')==='true';};
  function apply(){
    var w=fold(q.value).split(/\s+/).filter(Boolean), tags=chips.filter(pressed).map(function(b){return b.getAttribute('data-tag');}),
        onlyCert=cert&&pressed(cert), shown=0;
    cards.forEach(function(c){
      var t=fold(c.getAttribute('data-q')||''), ct=(c.getAttribute('data-tags')||'').split('|');
      var ok=w.every(function(x){return t.indexOf(x)>=0;})&&tags.every(function(x){return ct.indexOf(x)>=0;})&&(!onlyCert||c.hasAttribute('data-cert'));
      c.hidden=!ok; if(ok) shown++;});
    [].forEach.call(document.querySelectorAll('.lp-group'),function(g){
      var n=g.querySelectorAll('.lp-card:not([hidden])').length, c=g.querySelector('.lp-n');
      g.hidden=!n; if(c) c.textContent=n;});
    [].forEach.call(document.querySelectorAll('.lp-sub'),function(s){s.hidden=!s.querySelector('.lp-card:not([hidden])');});
    var active=w.length||tags.length||onlyCert;
    none.hidden=shown>0; clear.hidden=!active;
    live.textContent=active?(shown+' of '+cards.length+' dashboards'):'';
  }
  q.addEventListener('input',apply);
  q.addEventListener('keydown',function(e){if(e.key==='Escape'&&q.value){q.value='';apply();}});
  chips.concat(cert?[cert]:[]).forEach(function(b){b.addEventListener('click',function(){b.setAttribute('aria-pressed',String(!pressed(b)));apply();});});
  clear.addEventListener('click',function(){q.value='';chips.concat(cert?[cert]:[]).forEach(function(b){b.setAttribute('aria-pressed','false');});apply();q.focus();});
})();"#;

/// From this many dashboards on, the landing page gets a search field, tag
/// chips and "certified only" (and the served nav becomes a menu).
pub const LIST_SEARCH_MIN: usize = 9;

/// One dashboard on the landing page.
pub struct LandingItem<'a> {
    /// Its link (`/d/<id>`).
    pub href: String,
    /// Its header comments.
    pub meta: &'a crate::host::serving::DashboardMeta,
    /// When its file last changed (`YYYY-MM-DD`).
    pub updated: Option<String>,
}

/// The `/` page of a served folder (the locked server, `serve --dashboards`).
pub struct Landing<'a> {
    /// The server's theme (light and dark; `auto` follows the viewer's
    /// `prefers-color-scheme`).
    pub theme: &'a theme::ThemeSet,
    /// The installation's name, tagline, logo and favicon (the app-bar
    /// settings), if set.
    pub app: Option<&'a crate::host::app_brand::AppBrand>,
    pub items: Vec<LandingItem<'a>>,
}

/// The landing page: a header (the installation's name / logo / tagline, or
/// "Dashboards" and a count), the dashboards as cards in groups (ungrouped
/// first, then `-- @group` by name, `A / B` as a sub-heading; each card its
/// `-- @nav` label if set (else `-- @title`, with the full title as the
/// card's tooltip when `@nav` shortens it), description, tags, owner, ✓
/// certified, updated), and — from [`LIST_SEARCH_MIN`] dashboards — a search
/// field, tag chips and "certified only". Server-rendered and escaped; the
/// filters are a small inline script.
pub fn landing(l: &Landing) -> String {
    use std::collections::BTreeMap;
    let light = &l.theme.light;
    let base = l.theme.default_variant();
    let css = match l.theme.mode {
        theme::Mode::Auto => format!(
            "{}\n@media (prefers-color-scheme: dark){{{}}}\n{BASE_LANDING}",
            theme::page_css(light),
            l.theme.dark.css_vars(),
        ),
        _ => format!("{}\n{BASE_LANDING}", theme::page_css(base)),
    };
    let app = l.app;
    let name = app
        .and_then(|a| a.name.as_deref())
        .filter(|n| !n.is_empty())
        .unwrap_or("Dashboards");
    let n = l.items.len();
    let groups_n = l
        .items
        .iter()
        .filter_map(|i| i.meta.group.as_deref())
        .map(|g| g.split(" / ").next().unwrap_or(g))
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let count = format!(
        "{n} dashboard{}{}",
        if n == 1 { "" } else { "s" },
        match groups_n {
            0 => String::new(),
            1 => " in 1 group".into(),
            g => format!(" in {g} groups"),
        }
    );
    let tagline = app
        .and_then(|a| a.tagline.as_deref())
        .filter(|t| !t.is_empty())
        .map(|t| format!("{} · {count}", esc(t)))
        .unwrap_or_else(|| esc(&count).to_string());
    let ok = |u: &&str| crate::host::app_brand::image_url_ok(u);
    let light_logo = app.and_then(|a| a.logo.as_deref()).filter(ok);
    let dark_logo = app.and_then(|a| a.logo_dark.as_deref()).filter(ok);
    let logo = match (light_logo, dark_logo, l.theme.mode) {
        (None, _, _) => String::new(),
        (Some(u), Some(d), theme::Mode::Auto) => format!(
            "<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"{}\"><img class=\"lp-logo\" src=\"{}\" alt=\"\"></picture>",
            esc(d), esc(u)),
        (Some(_), Some(d), theme::Mode::Dark) => format!("<img class=\"lp-logo\" src=\"{}\" alt=\"\">", esc(d)),
        (Some(u), _, _) => format!("<img class=\"lp-logo\" src=\"{}\" alt=\"\">", esc(u)),
    };
    let show_name = app.and_then(|a| a.name_visible) != Some(false) || logo.is_empty();
    let h1 = if show_name {
        format!("<h1 class=\"lp-title\">{}</h1>", esc(name))
    } else {
        format!("<h1 class=\"lp-title sr-only\">{}</h1>", esc(name))
    };
    let favicon = app
        .and_then(|a| a.favicon.as_deref())
        .filter(|u| crate::host::app_brand::image_url_ok(u))
        .map(|u| format!("<link rel=\"icon\" href=\"{}\">", esc(u)))
        .unwrap_or_default();

    // group → sub-heading → cards; the key sorts the ungrouped first, then
    // case-insensitively (as the served nav, web/app.js servedNavGroups)
    let mut groups: BTreeMap<(bool, String), BTreeMap<String, Vec<String>>> = BTreeMap::new();
    let mut tag_n: BTreeMap<&str, usize> = BTreeMap::new();
    let mut any_cert = false;
    for it in &l.items {
        let m = it.meta;
        let (g, sub) = match m.group.as_deref() {
            Some(g) => match g.split_once(" / ") {
                Some((a, b)) => (a.to_string(), b.to_string()),
                None => (g.to_string(), String::new()),
            },
            None => (String::new(), String::new()),
        };
        for t in &m.tags {
            *tag_n.entry(t).or_default() += 1;
        }
        any_cert |= m.certified.is_some();
        let desc = m
            .description
            .as_deref()
            .map(|d| format!("<p class=\"lp-desc\">{}</p>", esc(d)))
            .unwrap_or_default();
        let mut meta = String::new();
        if let Some(d) = &m.certified {
            meta.push_str(&format!(
                "<span class=\"lp-cert\" title=\"Certified on {d}\">✓ certified</span>",
                d = esc(d)
            ));
        }
        if let Some(o) = &m.owner {
            meta.push_str(&format!("<span class=\"lp-owner\">{}</span>", esc(o)));
        }
        if let Some(u) = &it.updated {
            meta.push_str(&format!(
                "<span class=\"lp-updated\">Updated <time datetime=\"{u}\">{u}</time></span>",
                u = esc(u)
            ));
        }
        let tags: String = m
            .tags
            .iter()
            .map(|t| format!("<li>{}</li>", esc(t)))
            .collect();
        let tags = if tags.is_empty() {
            String::new()
        } else {
            format!("<ul class=\"lp-tags\" aria-label=\"Tags\">{tags}</ul>")
        };
        let q = [
            m.title.as_str(),
            m.nav.as_deref().unwrap_or(""),
            m.description.as_deref().unwrap_or(""),
            m.group.as_deref().unwrap_or(""),
            m.owner.as_deref().unwrap_or(""),
            &m.tags.join(" "),
        ]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
        // the compact `-- @nav` label when set (else `-- @title`); the full
        // title stays reachable as the link's tooltip so a shortened label
        // doesn't bury the business question it stands for.
        let label = m.nav_label();
        let card = format!(
            "<li class=\"lp-card\" data-q=\"{q}\" data-tags=\"{tg}\"{cert}>\
             <a class=\"lp-link\" href=\"{href}\"{nav_title}>{label}</a>{desc}\
             {meta_html}{tags}</li>",
            q = esc(&q),
            tg = esc(&m.tags.join("|")),
            cert = if m.certified.is_some() {
                " data-cert"
            } else {
                ""
            },
            href = esc(&it.href),
            nav_title = if m.nav.is_some() {
                format!(" title=\"{}\"", esc(&m.title))
            } else {
                String::new()
            },
            label = esc(label),
            meta_html = if meta.is_empty() {
                String::new()
            } else {
                format!("<p class=\"lp-meta\">{meta}</p>")
            },
        );
        groups
            .entry((!g.is_empty(), g.to_lowercase() + "\u{0}" + &g))
            .or_default()
            .entry(sub)
            .or_default()
            .push(card);
    }
    let mut body = String::new();
    for (i, ((grouped, key), subs)) in groups.into_iter().enumerate() {
        let gname = key.split_once('\u{0}').map(|(_, n)| n).unwrap_or("");
        let total: usize = subs.values().map(Vec::len).sum();
        let head = if grouped {
            format!(
                "<h2 class=\"lp-group-h\" id=\"lp-g{i}\">{} <span class=\"lp-n\" aria-label=\"dashboards\">{total}</span></h2>",
                esc(gname)
            )
        } else {
            String::new()
        };
        let label = if grouped {
            format!(" aria-labelledby=\"lp-g{i}\"")
        } else {
            " aria-label=\"Dashboards\"".to_string()
        };
        body.push_str(&format!("<section class=\"lp-group\"{label}>{head}"));
        for (sub, cards) in subs {
            if sub.is_empty() {
                body.push_str(&format!("<ul class=\"lp-cards\">{}</ul>", cards.concat()));
            } else {
                body.push_str(&format!(
                    "<div class=\"lp-sub\"><h3 class=\"lp-sub-h\">{}</h3><ul class=\"lp-cards\">{}</ul></div>",
                    esc(&sub),
                    cards.concat()
                ));
            }
        }
        body.push_str("</section>");
    }
    if l.items.is_empty() {
        body.push_str("<p class=\"lp-empty\">No dashboards to show.</p>");
    }

    let tools = if n >= LIST_SEARCH_MIN {
        let mut tags: Vec<(&str, usize)> = tag_n.into_iter().collect();
        tags.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let chips: String = tags
            .iter()
            .take(12)
            .map(|(t, _)| {
                format!(
                    "<button type=\"button\" class=\"lp-chip\" data-tag=\"{t}\" aria-pressed=\"false\">{t}</button>",
                    t = esc(t)
                )
            })
            .collect();
        let cert = if any_cert {
            "<button type=\"button\" class=\"lp-chip lp-chip-cert\" id=\"lp-cert\" aria-pressed=\"false\">✓ certified only</button>"
        } else {
            ""
        };
        format!(
            "<div class=\"lp-tools\" role=\"search\">\
             <input id=\"lp-q\" class=\"lp-q\" type=\"search\" placeholder=\"Search dashboards…\" \
             aria-label=\"Search dashboards\" autocomplete=\"off\">\
             <div class=\"lp-chips\" role=\"group\" aria-label=\"Filter\">{cert}{chips}\
             <button type=\"button\" class=\"lp-chip lp-clear\" id=\"lp-clear\" hidden>Clear</button></div>\
             <p class=\"lp-status\" id=\"lp-status\" role=\"status\"></p></div>"
        )
    } else {
        String::new()
    };
    let script = if n >= LIST_SEARCH_MIN {
        format!("<script>{LANDING_SCRIPT}</script>")
    } else {
        String::new()
    };
    format!(
        "<!doctype html><html lang=\"en\" data-theme=\"{tname}\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<meta name=\"color-scheme\" content=\"{scheme}\">{favicon}<title>{title}</title><style>{css}</style></head>\
<body class=\"dp-static dp-landing\"><div class=\"lp\">\
<header class=\"lp-head\">{logo}<div class=\"lp-head-text\">{h1}<p class=\"lp-tagline\">{tagline}</p></div></header>\
<main class=\"lp-main\">{tools}{body}<p id=\"lp-none\" class=\"lp-empty\" hidden>No dashboard matches.</p></main>\
</div>{script}</body></html>",
        tname = esc(&l.theme.name),
        scheme = match l.theme.mode {
            theme::Mode::Auto => "light dark",
            theme::Mode::Light => "light",
            theme::Mode::Dark => "dark",
        },
        title = esc(name),
    )
}

/// The landing page's own rules, after the theme tokens (tokens only, like
/// `web/theme-base.css`).
const BASE_LANDING: &str = include_str!("../web/landing.css");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::serving::parse_dashboard_meta;

    fn page(
        metas: &[crate::host::serving::DashboardMeta],
        app: Option<&crate::host::app_brand::AppBrand>,
    ) -> String {
        let set = theme::resolve("").unwrap();
        landing(&Landing {
            theme: &set,
            app,
            items: metas
                .iter()
                .enumerate()
                .map(|(i, m)| LandingItem {
                    href: format!("/d/x{i}"),
                    meta: m,
                    updated: Some("2026-10-17".into()),
                })
                .collect(),
        })
    }

    /// #1468: a story's static page is one column — its parts one after
    /// another with ids and a contents list, no tab bar or spans — and
    /// carries the title block.
    #[test]
    fn story_page_is_one_column_with_contents() {
        let set = theme::resolve("").unwrap();
        let panels = format!(
            "{}<figure class=\"panel dp-span-6\"></figure>{}<p>x</p></section>",
            tab_open("Results", false),
            tab_open("A & B", true)
        );
        let page = |story| {
            render(&StaticPage {
                theme: set.pick(theme::Variant::Light),
                fallback_title: "t",
                description: None,
                subtitle_html: String::new(),
                head_extra: String::new(),
                controls_html: String::new(),
                panels_html: panels.clone(),
                fit: false,
                story,
            })
        };
        let html = page(Some(StoryHead {
            author: Some("Ana <a>".into()),
            date: Some("2026-12-04".into()),
            r#abstract: Some("One.\n\nTwo.".into()),
            slides: false,
        }));
        assert!(html.contains("dp-static dp-story-static"), "{html}");
        assert!(html.contains("<p class=\"story-byline\">Ana &lt;a&gt; · 2026-12-04</p>"));
        assert!(html.contains("role=\"doc-abstract\"><p>One.</p><p>Two.</p></div>"));
        assert!(html.contains(
            "<li><a href=\"#part-1\">Results</a></li><li><a href=\"#part-2\">A &amp; B</a></li>"
        ));
        assert!(html.contains("<section id=\"part-2\" class=\"dp-tab\" data-tab=\"A &amp; B\">"));
        assert!(!html.contains("tablist") && !html.contains("grid dp-spans"));
        // the grid page keeps its tab bar and spans
        let grid = page(None);
        assert!(
            grid.contains("tablist") && grid.contains("grid dp-spans") && !grid.contains("dp-toc")
        );
        assert!(!html.contains("dp-deck") && !grid.contains("dp-deck"));
        // #1468 R6: slides — the deck's script and look, no contents list
        let deck = page(Some(StoryHead {
            slides: true,
            ..Default::default()
        }));
        assert!(deck.contains("dp-story-static") && deck.contains(SLIDES_SCRIPT));
        assert!(
            deck.contains(".dp-slide{") && !deck.contains("class=\"dp-toc\""),
            "{deck}"
        );
    }

    fn static_page(panels: &str) -> String {
        let set = theme::resolve("").unwrap();
        render(&StaticPage {
            theme: set.pick(theme::Variant::Light),
            fallback_title: "t",
            description: None,
            subtitle_html: String::new(),
            head_extra: String::new(),
            controls_html: String::new(),
            panels_html: panels.into(),
            fit: false,
            story: None,
        })
    }

    #[test]
    fn a_chart_with_steps_gets_the_stepper_1248() {
        let html = static_page(
            r#"<div class="panel"><svg data-story="[{&quot;k&quot;:&quot;a&quot;}]"></svg></div>"#,
        );
        let script = &html[html.rfind("<script>").unwrap()..];
        assert!(
            script.contains("function animKit") && script.contains("K.story(p,s)"),
            "{script}"
        );
        // a classic script: the module's `export` would be a syntax error
        assert!(!script.contains("export function"));
        assert!(!script.contains("</script>") || script.matches("</script>").count() == 1);
        // without steps, the page stays small
        let plain = static_page(r#"<div class="panel"><svg></svg></div>"#);
        assert!(!plain.contains("animKit"));
    }

    #[test]
    fn greek_letters_keep_their_case_1240() {
        assert_eq!(
            upper_keep_greek("Average cycle μ, min"),
            "AVERAGE CYCLE μ, MIN"
        );
        assert_eq!(
            upper_keep_greek("How much a job varies (τ)"),
            "HOW MUCH A JOB VARIES (τ)"
        );
        assert_eq!(upper_keep_greek("straße"), "STRASSE");
        let set = theme::resolve("").unwrap();
        let page = |panels: &str| {
            render(&StaticPage {
                theme: set.pick(theme::Variant::Light),
                fallback_title: "t",
                description: None,
                subtitle_html: String::new(),
                head_extra: String::new(),
                controls_html: String::new(),
                panels_html: panels.into(),
                fit: false,
                story: None,
            })
        };
        let greek =
            page(r#"<div class="panel"><div class="metric-cap">Average cycle μ</div></div>"#);
        let script = &greek[greek.rfind("<script>").unwrap()..];
        assert!(script.contains("function keepMathCase") && !script.contains("export function"));
        assert!(!page(r#"<div class="panel">Plain</div>"#).contains("keepMathCase"));
    }

    #[test]
    fn landing_page() {
        let metas = [
            parse_dashboard_meta("z", "-- @title Zeta\nSELECT 1;"),
            parse_dashboard_meta(
                "s",
                "-- @title Weekly <sales>\n-- @group Sales / EMEA\n-- @tags kpi\n-- @owner Fin & Co\n-- @certified 2026-10-15\n-- @description Which \"stores\" sell?\nSELECT 1;",
            ),
            parse_dashboard_meta("o", "-- @title Ops board\n-- @group ops\nSELECT 1;"),
            parse_dashboard_meta("m", "-- @title Margin\n-- @group Sales\nSELECT 1;"),
        ];
        let html = page(&metas, None);
        let at = |s: &str| html.find(s).unwrap_or_else(|| panic!("{s} missing"));
        // ungrouped first, then the groups by name (case-insensitive) with
        // counts, a sub-heading for `A / B`
        assert!(at(">Zeta<") < at(">ops <") && at(">ops <") < at(">Sales <"));
        assert!(at(">Sales <") < at(">Margin<") && at(">Margin<") < at(">EMEA</h3>"));
        assert!(at(">EMEA</h3>") < at("Weekly &lt;sales&gt;"));
        assert!(
            html.contains("aria-label=\"dashboards\">2</span>"),
            "Sales counts 2"
        );
        assert!(html.contains("✓ certified") && html.contains("Certified on 2026-10-15"));
        assert!(html.contains("<span class=\"lp-owner\">Fin &amp; Co</span>"));
        assert!(html.contains("<p class=\"lp-desc\">Which &quot;stores&quot; sell?</p>"));
        assert!(html.contains("<time datetime=\"2026-10-17\">"));
        assert!(html.contains("<h1 class=\"lp-title\">Dashboards</h1>"));
        assert!(html.contains("4 dashboards in 2 groups"));
        assert!(
            html.contains("prefers-color-scheme: dark"),
            "the default theme follows the viewer"
        );
        assert!(!html.contains("Powered by"));
        assert!(
            !html.contains("id=\"lp-q\"") && !html.contains("<script>"),
            "no filters for 4"
        );
        // the filters from LIST_SEARCH_MIN on
        let many: Vec<_> = (0..LIST_SEARCH_MIN).map(|_| metas[1].clone()).collect();
        let html = page(&many, None);
        assert!(
            html.contains("id=\"lp-q\"")
                && html.contains("id=\"lp-cert\"")
                && html.contains("data-tag=\"kpi\"")
        );
        assert!(html.contains("<script>"));
        // the installation's name, tagline and logo
        let mut app = crate::host::app_brand::AppBrand::default();
        app.set("name", "Bakery <BI>", false).unwrap();
        app.set("tagline", "Sales & stock", false).unwrap();
        app.set("logo", "https://example.com/l.png", false).unwrap();
        let html = page(&metas[..1], Some(&app));
        assert!(html.contains("<h1 class=\"lp-title\">Bakery &lt;BI&gt;</h1>"));
        assert!(html.contains("Sales &amp; stock · 1 dashboard"));
        assert!(html.contains("<img class=\"lp-logo\" src=\"https://example.com/l.png\""));
        assert!(html.contains("<title>Bakery &lt;BI&gt;</title>"));
        // logo_dark (#198): auto mode uses <picture>, dark mode uses the dark logo
        app.set("logo_dark", "https://example.com/d.png", false)
            .unwrap();
        let html = page(&metas[..1], Some(&app));
        assert!(html.contains("srcset=\"https://example.com/d.png\""));
        assert!(html.contains("<img class=\"lp-logo\" src=\"https://example.com/l.png\""));
        let dark_set = theme::resolve("dark").unwrap();
        assert!(matches!(dark_set.mode, theme::Mode::Dark));
        let html = landing(&Landing {
            theme: &dark_set,
            app: Some(&app),
            items: vec![],
        });
        assert!(html.contains("src=\"https://example.com/d.png\""));
        assert!(!html.contains("<picture>"));
        assert!(page(&[], None).contains("No dashboards to show."));
    }

    /// #355: a card shows `-- @nav` in place of `-- @title` when set, with
    /// the full title kept as the link's tooltip; without `-- @nav` the
    /// card still shows `-- @title` and carries no such tooltip.
    #[test]
    fn landing_card_prefers_nav_label() {
        let metas = [
            parse_dashboard_meta(
                "s",
                "-- @title Which products depend on this supplier, and how badly?\n\
                 -- @nav Supplier risk\nSELECT 1;",
            ),
            parse_dashboard_meta("o", "-- @title Ops board\nSELECT 1;"),
        ];
        let html = page(&metas, None);
        assert!(
            html.contains(">Supplier risk<"),
            "shows the short @nav label"
        );
        assert!(
            !html.contains(">Which products depend"),
            "the long @title is not the visible label"
        );
        assert!(
            html.contains("title=\"Which products depend on this supplier, and how badly?\""),
            "the full @title is kept as the card's tooltip"
        );
        // without @nav, the title is the label and gets no such tooltip
        assert!(html.contains(">Ops board<"));
        assert!(!html.contains("title=\"Ops board\""));
    }
}

#[cfg(test)]
mod slot_tests {
    use super::*;
    use crate::height::PanelHeight;
    use crate::Role;

    /// #1292: a ::SPAN / ::HEIGHT statement sizes the next panel; nothing
    /// set on a page without spans keeps the old 460 × 300.
    #[test]
    fn span_and_height_size_the_panel() {
        let mut s = Slot::default();
        assert_eq!(s.size(false), (460, 300));
        // #1345: on a page with spans, drawn at its width on the grid
        assert_eq!(s.size(true), (637, 300));
        assert_eq!(s.class(), "");
        assert!(s.read(&[(0, Role::Span)], one("12")));
        assert!(s.read(&[(0, Role::Height)], one("680")));
        assert_eq!(s.size(true), (1334, 680));
        assert_eq!(s.class(), " dp-span-12");
        let mut s = Slot::default();
        s.read(&[(0, Role::Span)], one("6"));
        assert_eq!(s.size(true), (637, 300));
        // a ratio of the width; out-of-range spans clamp; junk is ignored
        let mut s = Slot::default();
        s.read(&[(0, Role::Span)], one("40"));
        s.height = Some(PanelHeight::Ratio(0.5));
        assert_eq!(s.size(true), (1334, 667));
        let mut s = Slot::default();
        s.read(&[(0, Role::Span)], one("wide"));
        assert_eq!(s, Slot::default());
        assert!(!s.read(&[(0, Role::Title)], one("x")));
    }

    /// #1345: every top-level drawing gets its class, a nested one not.
    #[test]
    fn a_phone_drawing_marks_each_top_level_svg() {
        let two = "<svg a><text/></svg><svg b><svg c></svg></svg>".to_string();
        assert_eq!(
            with_phone(two.clone(), Some("<svg n></svg>".into())),
            "<svg class=\"dp-wide\" a><text/></svg><svg class=\"dp-wide\" b><svg c></svg></svg><svg class=\"dp-narrow\" n></svg>"
        );
        assert_eq!(
            with_phone("<pre>e</pre>".into(), Some("<svg n></svg>".into())),
            "<pre>e</pre>"
        );
        assert_eq!(with_phone(two.clone(), None), two);
    }

    fn one(v: &str) -> impl Fn(usize) -> Option<String> + '_ {
        move |i| (i == 0).then(|| v.to_string())
    }

    /// #1286: one statement may set both, each from its own column.
    #[test]
    fn one_statement_sets_span_and_height() {
        let mut s = Slot::default();
        let roles = [(0, Role::Span), (1, Role::Height)];
        assert!(Slot::is_layout(&roles));
        assert!(s.read(&roles, |i| Some(["12", "680"][i].to_string())));
        assert_eq!(s.size(true), (1334, 680));
        assert!(!Slot::is_layout(&[(0, Role::Span), (1, Role::Title)]));
        assert_eq!(
            Slot::query(&roles, "SELECT 6, 6;"),
            "SELECT * FROM (\nSELECT 6, 6\n) AS dp_layout(c0, c1) LIMIT 1"
        );
    }

    #[test]
    fn a_page_with_a_span_gets_the_twelve_column_grid() {
        let t = theme::default_light();
        let page = |panels: &str| {
            render(&StaticPage {
                theme: &t,
                fallback_title: "t",
                description: None,
                subtitle_html: String::new(),
                head_extra: String::new(),
                controls_html: String::new(),
                panels_html: panels.into(),
                fit: false,
                story: None,
            })
        };
        assert!(page("<figure class=\"panel dp-span-12\"></figure>")
            .contains("class=\"grid dp-spans\""));
        assert!(page("<figure class=\"panel\"></figure>").contains("class=\"grid\""));
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;
    use crate::sql::plan;

    /// #400: a static page fits only for a dashboard-wide ::FIT (no tabs,
    /// not inside a ::VIEW), with CSS alone.
    #[test]
    fn static_fit_only_for_a_dashboard_wide_fit() {
        let chart = "SELECT 1 AS x ::XAXIS, 2 AS y ::BARCHART;";
        assert!(static_fit(&plan(&format!("SELECT 'fit'::FIT; {chart}"))));
        assert!(!static_fit(&plan(chart)));
        assert!(!static_fit(&plan(&format!(
            "SELECT 'A'::TAB; SELECT 'fit'::FIT; {chart}"
        ))));
        assert!(!static_fit(&plan(&format!(
            "SELECT 'L' AS v ::VIEW; SELECT 'fit'::FIT; {chart} SELECT 'B' AS v ::VIEW; {chart}"
        ))));
    }

    #[test]
    fn a_fitted_static_page_sizes_rows_with_css_only() {
        let t = theme::default_light();
        let page = |fit| {
            render(&StaticPage {
                theme: &t,
                fallback_title: "x",
                description: None,
                subtitle_html: String::new(),
                head_extra: String::new(),
                controls_html: String::new(),
                panels_html: "<figure class=\"panel\"><svg viewBox=\"0 0 460 300\"></svg></figure>"
                    .into(),
                fit,
                story: None,
            })
        };
        let on = page(true);
        assert!(on.contains("<body class=\"dp-static dp-fit\">"));
        assert!(on.contains("<div class=\"dp-fit-grid\"><figure class=\"panel\">"));
        assert!(on.contains("height:100vh") && on.contains("grid-auto-rows:minmax(120px,1fr)"));
        assert!(
            !FIT_CSS.contains("transform"),
            "scaled by viewBox, not a CSS transform"
        );
        let off = page(false);
        assert!(
            off.contains("<body class=\"dp-static\">")
                && !off.contains("<div class=\"dp-fit-grid\">")
        );
    }
}
