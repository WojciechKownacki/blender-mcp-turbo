Build or change the Blender scene: runs a list of steps in order, as one undo step. Put a whole model into one call. Returns every step's result and the world bounds (min, max) of every object it changed, so sizes and contacts can be checked without another call. It stops at the first failing step and names it; earlier steps stay done.

Metres, degrees, Z up, front is -Y. Colours are '#rrggbb' or linear [r,g,b]. target: a name, a list, a pattern like 'Leg*', or 'selected'. "as":"x" saves a result, later steps use it as "$x" (or as the start of a path: "x.name").

MESHES, centred on their origin. All take these common keys too: name, location ([x,y,z], or a list of points to make linked copies), rotation, scale, parent, collection, material (name or {name,color,...}), modifiers ([{type:"BEVEL",width:0.01,segments:3},...]), smooth (true, false or angle), props, replace:true (rebuild the object with this name in place).
box {size,cuts} | cylinder {radius,radius_top,height,segments,cuts,caps} | sphere {radius,segments,rings or quads:n} | torus {radius,tube,segments,sides} | plane {size:[x,y],cuts}
lathe {profile:[[radius,z],...],profile_steps,segments,angle,closed,caps}
sweep {path:[[x,y,z],...],radius or section:[[x,y],...],path_steps,closed,taper:[...],twist,caps}
loft {sections:[[[x,y,z],...],...],steps,closed,ring,caps}
extrude {outline:[[x,y],...],height,taper} upward from z=0
surface {x,y,z: formulas in u,v; u:[a,b],v:[a,b],segments:[n,m],wrap:[bool,bool],constants}
terrain {size,cuts,height: formula in x,y like "2*fbm(x/4,y/4,6)",constants}
blend {parts:[{shape:sphere|box|cylinder|torus|capsule,at,rotation,radius or [rx,ry,rz],size,height,tube,to,radius_end,round,cut:true,smoothness}],smoothness,mirror,detail:64} melts bodies into one skin of quads, for creatures, handles and other organic forms; mirror copies x>0 to x<0
mesh {vertices,faces,edges,uvs}
*_steps and steps above 1 round the line through the given points.

OTHER OBJECTS, with the common keys
curve {points or splines:[{points,closed}],kind:BEZIER|POLY|NURBS,closed,radius,resolution,extrude,flat:true to fill outlines with holes} | text {text,size,extrude,bevel,align,font}
light {type:AREA|SUN|SPOT|POINT,power,color,size,look_at,data} | camera {lens,look_at,active,data} | empty {display,size}
armature {bones:[{name,head,tail,parent,connect,roll}]} | strokes {strokes:[{points,radius,closed,material}],target,layer,frame} | object {type:METABALL|LATTICE|GREASEPENCIL|VOLUME|POINTCLOUD|CURVES|LIGHT_PROBE|SPEAKER|SURFACE,data}

CHANGE
edit {target,location,move,rotation,scale,look_at,parent,collection,material,smooth,origin:"center"|"bottom"|[x,y,z],apply:"modifiers"|"transform"|"scale",hide,select,active,rename,props:{"data.energy":5}}
copy {target,location or offset+count,name,linked} | delete {target} | join {target,name}
modifier {target,type,name,apply,remove,inputs (geometry nodes), and any property of the modifier}
bmesh {target,do:[{op,on:{faces|edges|verts: "all"|"new"|[indices]|{normal,angle,min,max,sharp,along,boundary,material,sides,nearest}},...}]} with op extrude {by,scale,rotate}, inset {thickness,depth,individual}, transform {by,scale,rotate,pivot}, delete, mark {crease,bevel_weight,seam,sharp,material}, or any bmesh.ops name (bevel {offset,segments,affect:"EDGES"}, subdivide_edges {cuts}, bridge_loops, ...). Object coordinates.
scatter {on,instance: object or collection,count or density,distance,scale:[min,max],upright,slope,seed,name} thousands of light instances over a surface
weights {target,groups:{name:{on,weight}}} | shape_key {target,name,value,do}

SHADING, ANIMATION
material {name,target,color,metallic,roughness,transmission,emission,emission_strength,coat,ior,alpha,normal,...; a value may be {image:path}}
nodes {tree:"material:NAME"|"world"|"compositor"|"geometry:NAME"|path,nodes:{id:{type,inputs:{},ramp:[[pos,color]],properties}},links:["a.Out -> b.In"],clear,remove,interface:[{name,type,in_out}],target}
world {color,strength,image,sky,rotation}
keys {target or path,bone,property:"location"|"rotation"|any,keys:[[frame,value],...],interpolation,cyclic}

EVERYTHING ELSE (find names and examples with search)
set {path,value or props} any property, e.g. scene.render.resolution_x
call {path,args,kwargs} any data function, e.g. data.objects["A"].vertex_groups.new
op {id,args,target,active,mode:"EDIT",elements,editor} any operator
