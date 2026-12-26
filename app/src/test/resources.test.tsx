import {render,screen} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {expect,it,vi} from "vitest";
import {ClientContext} from "../api/store";
import {Resources} from "../views/Resources";
import {FakeClient,makeProject} from "./fixtures";
import {amount,historyWithUnits,poolReadings} from "../api/resources";

it("keeps unknown separate from zero and sends a revisioned owner intent",async()=>{
  const project=makeProject("alpha");
  const row={label:"GPU",unit:"CU",window:"lifetime" as const,access:"CLI",capability:"training",revision:"one",
    planned:25000,actual:null,limit:40000,observation:null,session:null,mode:"adaptive" as const,
    conflicts:[],history:[],adjustment:null,overallocated:false,stale:false};
  project.resources={gpu:row};
  const client=Object.assign(new FakeClient(),{adjustResource:vi.fn().mockResolvedValue({event_id:"two"})});
  const view=()=> <ClientContext.Provider value={client}><Resources projects={[project]} refresh={undefined} canMutate/></ClientContext.Provider>;
  const user=userEvent.setup();
  const {rerender}=render(view());
  expect(amount(0,"CU")).toBe("0 CU");
  expect(amount(null,"CU")).toBe("—");
  await user.click(screen.getByRole("button",{name:/GPU/}));
  await user.click(screen.getByRole("button",{name:"Plan"}));
  const value=screen.getByRole("spinbutton");
  await user.clear(value);
  await user.type(value,"35");
  await user.type(screen.getByLabelText("Reason"),"training");
  await user.click(screen.getByText("Save"));
  expect(client.adjustResource).toHaveBeenCalledWith(expect.objectContaining({project:"alpha",change:{meter:"gpu",base:"one",reason:"training",action:{kind:"allocate",planned:35000}}}));
  await user.click(screen.getByRole("button",{name:"Plan"}));
  row.revision="two";
  rerender(view());
  expect(screen.getByRole("alert")).toHaveTextContent("Changed elsewhere");
  expect(screen.getByText("Save")).toBeDisabled();
});

it("shows one measured balance and links without copying a grant or spend",async()=>{
  const a=makeProject("alpha"), b=makeProject("beta"), c=makeProject("gamma");
  const row={label:"GPU",unit:"CU",window:"lifetime" as const,access:"CLI",capability:"training",revision:"one",
    planned:25000,actual:1000,limit:40000,session:"private",mode:"adaptive" as const,
    conflicts:[],history:[],adjustment:null,overallocated:false,stale:false,
    observation:{remaining:42000,at:"2026-12-20T12:00:00Z",source:"meter",confidence:"measured",reset:null,unassigned_delta:null}};
  const next={...row,window:"week" as const,observation:{...row.observation,reset:"2026-12-22T12:00:00Z"}};
  expect(poolReadings([next,{...next,observation:{...next.observation,reset:"2026-12-23T12:00:00Z"}}])).toHaveLength(2);
  expect(poolReadings([{...row,stale:true},{...row,observation:{...row.observation,confidence:"partial"}}])).toEqual([]);
  a.resources={gpu:row};
  b.resources={gpu:{...row,observation:{...row.observation,at:"2026-12-20T11:00:00Z",remaining:50000}}};
  const client=Object.assign(new FakeClient(),{adjustResource:vi.fn().mockResolvedValue({})});
  const user=userEvent.setup();
  render(<ClientContext.Provider value={client}><Resources projects={[a,b,c]} openProject={vi.fn()} refresh={undefined} canMutate/></ClientContext.Provider>);
  expect(screen.getAllByText("42 CU")).toHaveLength(1);
  expect(screen.queryByText("50 CU")).toBeNull();
  await user.click(screen.getByRole("button",{name:"Add"}));
  await user.selectOptions(screen.getByLabelText("Project"),"gamma");
  await user.selectOptions(screen.getByLabelText("Resource pool"),screen.getByRole("option",{name:/GPU/}));
  await user.type(screen.getByLabelText("Reason"),"share");
  await user.click(screen.getByText("Save"));
  expect(client.adjustResource).toHaveBeenCalledWith(expect.objectContaining({project:"gamma",change:{meter:"gpu",reason:"share",
    action:{kind:"declare",label:"GPU",unit:"CU",window:"lifetime",access:"CLI",capability:"training"}}}));
});

it("edits every field, removes a wrong meter and restores it",async()=>{
  const project=makeProject("alpha");
  const row={label:"Claude 5h",unit:"percent",window:"five_hours" as const,access:"CLI",capability:"code",revision:"one",
    planned:null,actual:null,limit:null,session:"s",mode:"observe" as const,
    conflicts:[],history:[],adjustment:null,overallocated:false,stale:false,
    observation:{remaining:90000,at:"2026-12-20T12:00:00Z",source:"meter",confidence:"measured",reset:"2026-12-20T15:00:00Z",unassigned_delta:null}};
  project.resources={"claude-5h":row};
  const client=Object.assign(new FakeClient(),{adjustResource:vi.fn().mockResolvedValue({event_id:"two"})});
  const view=()=> <ClientContext.Provider value={client}><Resources projects={[project]} refresh={undefined} canMutate/></ClientContext.Provider>;
  const user=userEvent.setup();
  const {rerender}=render(view());
  await user.click(screen.getByRole("button",{name:/Claude 5h/}));
  expect(screen.queryByRole("button",{name:"Plan"})).toBeNull();
  await user.click(screen.getByRole("button",{name:"Edit"}));
  expect(screen.queryByText(/Clears the reading/)).toBeNull();
  await user.selectOptions(screen.getByLabelText("Window"),"week");
  expect(screen.getByRole("status")).toHaveTextContent("Clears the reading");
  await user.type(screen.getByLabelText("Reason"),"wrong window");
  await user.click(screen.getByText("Save"));
  expect(client.adjustResource).toHaveBeenLastCalledWith(expect.objectContaining({change:{meter:"claude-5h",base:"one",reason:"wrong window",
    action:{kind:"declare",label:"Claude 5h",unit:"percent",window:"week",access:"CLI",capability:"code"}}}));

  await user.click(screen.getByRole("button",{name:"Remove"}));
  await user.type(screen.getByLabelText("Reason"),"no such window");
  await user.click(screen.getAllByRole("button",{name:"Remove"}).find(b=>b.getAttribute("type")==="submit")!);
  expect(client.adjustResource).toHaveBeenLastCalledWith(expect.objectContaining({change:{meter:"claude-5h",base:"one",reason:"no such window",action:{kind:"remove"}}}));

  project.resources={"claude-5h":{...row,removed:true,observation:null}};
  rerender(view());
  expect(screen.queryByRole("button",{name:/Claude 5h/})).toBeNull();
  await user.click(screen.getByText("Removed · 1"));
  await user.click(screen.getByRole("button",{name:"Restore"}));
  await user.type(screen.getByLabelText("Reason"),"needed");
  await user.click(screen.getAllByRole("button",{name:"Restore"}).find(b=>b.getAttribute("type")==="submit")!);
  expect(client.adjustResource).toHaveBeenLastCalledWith(expect.objectContaining({change:{meter:"claude-5h",base:"one",reason:"needed",
    action:{kind:"declare",label:"Claude 5h",unit:"percent",window:"five_hours",access:"CLI",capability:"code"}}}));
});

it("shows an old amount in the unit it was recorded in",()=>{
  const at="2026-12-20T12:00:00Z";
  const record=(id:string,base:string|undefined,action:{kind:string;unit?:string;total?:number},conflict=false)=>({id,at,session:null,conflict,change:{...(base?{base}:{}),reason:"r",action}});
  const row={unit:"USD",history:[record("1",undefined,{kind:"declare",unit:"CU"}),record("2","1",{kind:"consume",total:1000}),record("3","2",{kind:"declare",unit:"USD"}),
    record("4","2",{kind:"consume",total:2000},true),record("5","3",{kind:"consume",total:3000})]};
  expect(historyWithUnits(row as unknown as Parameters<typeof historyWithUnits>[0]).map(h=>h.unit)).toEqual(["USD","CU","USD","CU","CU"]);
});

it("drops an unused reading once the window runs, and keeps a contested removal in view",async()=>{
  const reading=(remaining:number,at:string,reset:string|null)=>({label:"Claude",unit:"%",window:"five_hours" as const,access:"CLI",capability:"code",revision:"one",
    planned:null,actual:null,limit:null,session:null,mode:"observe" as const,conflicts:[] as string[],history:[],adjustment:null,overallocated:false,stale:false,
    observation:{remaining,at,source:"meter",confidence:"measured",reset,unassigned_delta:null}});
  const unused=reading(100000,"2026-12-20T10:00:00Z",null);
  const running=reading(40000,"2026-12-20T11:00:00Z","2026-12-20T15:00:00Z");
  expect(poolReadings([unused,running]).map(o=>o.remaining)).toEqual([40000]);
  expect(poolReadings([unused]).map(o=>o.remaining)).toEqual([100000]);

  const project=makeProject("alpha");
  project.resources={"claude-5h":{...unused,removed:true,conflicts:["two"]}};
  render(<ClientContext.Provider value={Object.assign(new FakeClient(),{adjustResource:vi.fn()})}><Resources projects={[project]} refresh={undefined} canMutate/></ClientContext.Provider>);
  expect(screen.getByText("Conflicting edits")).toBeInTheDocument();
  await userEvent.setup().click(screen.getByRole("button",{name:/Claude/}));
  expect(screen.getByRole("button",{name:"Resolve conflict"})).toBeInTheDocument();
  expect(screen.queryByRole("button",{name:"Edit"})).toBeNull();
  expect(screen.queryByText(/^Removed/)).toBeNull();
});

it("shows what is left and when it resets on one line",()=>{
  const now="2026-12-20T12:00:00Z";
  const row=(label:string,remaining:number|null,reset:string|null,more={})=>({label,unit:"percent",window:"week" as const,access:"subscription",capability:"models",revision:"one",
    planned:null,actual:null,limit:null,session:null,mode:"observe" as const,conflicts:[],history:[],adjustment:null,overallocated:false,stale:false,
    observation:remaining===null?null:{remaining,at:"2026-12-20T11:40:00Z",source:"meter",confidence:"measured",reset,unassigned_delta:null},...more});
  const project=makeProject("alpha");
  project.resources={low:row("Low",8000,"2026-12-21T03:00:00Z"),far:row("Far",72000,"2026-12-23T13:00:00Z"),fresh:row("Fresh",100000,null),
    none:row("None",null,null),past:row("Past",68000,"2026-12-20T11:50:00Z",{stale:true})};
  render(<ClientContext.Provider value={new FakeClient()}><Resources projects={[project]} refresh={undefined} canMutate now={now}/></ClientContext.Provider>);
  const line=(name:RegExp)=>screen.getByRole("button",{name}).textContent;
  expect(line(/^Low/)).toMatch(/8%.*Resets in 15h/);
  expect(line(/^Far/)).toMatch(/72%.*Resets in 3d/);
  expect(line(/^Fresh/)).toMatch(/100%.*Not started/);
  expect(line(/^None/)).toMatch(/No reading yet/);
  expect(line(/^Past/)).toMatch(/68%.*Reset since/);
});
