//! The tree of roles of a page on both engines. The form is that of `differences`.
use super::differences::Case;

pub const CASES: &[Case] = &[
    (
        "a form",
        "<h1>Invoices</h1><form aria-label=New><label>Customer <select id=c><option>None</option><option selected>Acme SL</option></select></label><label for=d>Concept</label><input id=d value='Two words'><input placeholder=Notes><input aria-label=Search placeholder='By name' type=search><textarea aria-label=Text>a\nb</textarea><label><input type=checkbox checked> I accept</label><input type=radio name=r aria-label=One><input type=file><input type=submit><button disabled>Issue</button><button type=button aria-pressed=true>Bold</button><input type=password aria-label=Secret value=abc><input type=number aria-label=Base value=100></form>",
        "tree",
    ),
    (
        "a table",
        "<table><caption>All</caption><thead><tr><th>Customer</th><th>Total</th></tr></thead><tbody><tr><td>Acme SL</td><td>121.00 €</td></tr><tr><td><a href=/invoices/1>Globex: one</a></td><td><button>Pay</button><button>Delete</button></td></tr><tr><th scope=row>Sum</th><td>- 3</td></tr></tbody></table>",
        "tree",
    ),
    (
        "lists and links",
        "<nav aria-label=Main><ul><li><a href=/a>Home</a></li><li><a href=/b aria-current=page><b>Bills</b> <span>3</span></a></li><li><a>Nothing</a></li></ul></nav><ol><li>One</li><li><p>Two</p></li></ol><a href='data:text/plain,abc'>Data</a><a href=#><img alt=Logo></a><a href=/x><img></a>",
        "tree",
    ),
    (
        "boxes",
        "<div><div><div>Deep</div></div></div><div><span>a</span><span>b</span></div><div><p>One</p><p>Two</p></div><div>Text <b>bold</b> and <i>more</i><br>next</div><div></div><section><h2>Title</h2>Some</section><article><header>Head</header></article>",
        "tree",
    ),
    (
        "pointer",
        "<style>.p{cursor:pointer}</style><div class=p><span>Open</span><div>it</div></div><div class=p style='width:20px;height:20px'></div><svg class=p width=9 height=9></svg><svg width=9 height=9></svg><button class=p><span class=p>In</span></button><div style='pointer-events:none'><button>Off</button></div>",
        "tree",
    ),
    (
        "hidden parts",
        "<div hidden>No</div><div aria-hidden=true>Seen <button>B</button></div><div style='visibility:hidden'>No<b style='visibility:visible'>Yes</b></div><div style='display:contents'><p>In</p></div><div style='width:0;height:0;overflow:hidden'>Zero</div><script>1</script><style>a{}</style><template>t</template>",
        "tree",
    ),
    (
        "states",
        "<div role=alert>Bad: it failed</div><p role=status>Issued</p><details open><summary>More</summary>In</details><details><summary>Less</summary>Out</details><button aria-expanded=true>Menu</button><div role=tablist><div role=tab aria-selected=true>A</div><div role=tab>B</div></div><input aria-label=Mail aria-invalid=true><h3>Three</h3><div role=heading aria-level=5>Five</div><div role=checkbox aria-checked=mixed aria-label=Some></div><div role=dialog aria-labelledby=t><h2 id=t>Delete?</h2><button>Yes</button></div>",
        "tree",
    ),
    (
        "quotes",
        "<p>true</p><p>12</p><p>- dash</p><p>a: b</p><p># no</p><p>say \"hi\"</p><p>it's {x}</p><button>it's: \"q\"</button><p>\\back: slash</p><p>  spaces   in  </p><p>€ `x`</p><p>[x]</p>",
        "tree",
    ),
    (
        "names from inside",
        "<button><span>Save</span> <span>all</span></button><button><svg width=9 height=9><title>Close</title></svg></button><a href=/a><div>Card</div><div>Text of it</div></a><h2><a href=/b>Linked</a></h2><label>Name <input></label><label><span>City</span><input></label><button aria-label=Edit><i>x</i></button><button title=Tip></button><figure><img alt=Pic><figcaption>Cap</figcaption></figure><fieldset><legend>Group</legend><input aria-label=In></fieldset>",
        "tree",
    ),
    (
        "style sheets and slots",
        "<style>.b::before{content:'Before '}.a::after{content:'*'}</style><p class=b>x</p><button class=a>Need</button><div id=h></div><script>const root = document.getElementById('h').attachShadow({mode:'open'}); root.innerHTML='<button>Shadow</button><slot></slot>'; document.getElementById('h').append('light')</script><div aria-owns=o></div><p id=o>Owned</p>",
        "tree",
    ),
];

pub const DIFFERENT: &[(&str, &str, &str)] = &[];
